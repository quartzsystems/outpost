// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

// The lists of labels in Admin, each with its own data: one page,
// LabelsPage, shows any of them.

import {
  useMutation,
  useQuery,
  type UseMutationResult,
  type UseQueryResult,
} from "@tanstack/react-query";
import {
  labelsQueryOptions,
  useArchiveLabel,
  useCreateLabel,
  useRenameLabel,
  type LabelSummary,
} from "../organizations/queries";
import { LABEL_KIND_TEXT, type AdminLabelKind, type LabelKindText } from "./labelKinds";

/** One entry of a list, with how many things have it. */
export interface LabelRow {
  id: string;
  name: string;
  count: number;
}

/** What the add and rename form sends. */
export interface LabelInput {
  name: string;
}

export interface LabelList {
  kind: AdminLabelKind;
  text: LabelKindText;
  /** Keeps the table's column widths apart from other tables'. */
  tableId: string;
  useRows: () => UseQueryResult<LabelRow[]>;
  useCreate: () => UseMutationResult<unknown, Error, LabelInput>;
  useRename: () => UseMutationResult<unknown, Error, LabelInput & { id: string }>;
  useArchive: () => UseMutationResult<void, Error, string>;
}

const organizationRows = (labels: LabelSummary[]): LabelRow[] =>
  labels.map((l) => ({ id: l.id, name: l.name, count: l.organization_count }));

/** Takes the form's input for a mutation that wants only a name (and an id). */
function useByName<I, V>(mutation: UseMutationResult<unknown, Error, V>, of: (input: I) => V) {
  return useMutation({ mutationFn: (input: I) => mutation.mutateAsync(of(input)) });
}

function useTypeRows() {
  return useQuery({ ...labelsQueryOptions("type"), select: organizationRows });
}

function useStatusRows() {
  return useQuery({ ...labelsQueryOptions("status"), select: organizationRows });
}

export const LABEL_LISTS: Record<AdminLabelKind, LabelList> = {
  type: {
    kind: "type",
    text: LABEL_KIND_TEXT.type,
    tableId: "organization-types",
    useRows: useTypeRows,
    useCreate: () => useByName(useCreateLabel("type"), (i: LabelInput) => i.name),
    useRename: () => useByName(useRenameLabel("type"), (i: LabelInput & { id: string }) => i),
    useArchive: () => useArchiveLabel("type"),
  },
  status: {
    kind: "status",
    text: LABEL_KIND_TEXT.status,
    tableId: "organization-statuses",
    useRows: useStatusRows,
    useCreate: () => useByName(useCreateLabel("status"), (i: LabelInput) => i.name),
    useRename: () => useByName(useRenameLabel("status"), (i: LabelInput & { id: string }) => i),
    useArchive: () => useArchiveLabel("status"),
  },
};
