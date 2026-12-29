// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Button,
  Group,
  Modal,
  MultiSelect,
  Stack,
  Switch,
  Tabs,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { IconInfoCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { companiesQueryOptions } from "../admin/companiesQuery";
import { useAllCompanies } from "../auth/guards";
import { groupsQueryOptions } from "../groups/queries";
import { DevicePicker } from "../jobs/TargetFields";
import { sitePackagesQueryOptions } from "../packages/queries";
import { SaveError } from "../policies/PolicyFields";
import { readKbs } from "./kbs";
import { useSaveExclusion, type AssignmentKind, type Exclusion } from "./queries";

/** Adds an exclusion, or edits one; closed while null. */
export function ExclusionModal({ of, onClose }: { of: Exclusion | "new" | null; onClose: () => void }) {
  return (
    <Modal
      opened={of !== null}
      onClose={onClose}
      title={of === "new" ? "Add Exclusion" : "Edit Exclusion"}
      size="lg"
      centered
      closeOnClickOutside={false}
    >
      {of !== null && <Form exclusion={of === "new" ? null : of} onClose={onClose} />}
    </Modal>
  );
}

type Assigned = Record<AssignmentKind, string[]>;

function assignedOf(exclusion: Exclusion | null): Assigned {
  const ids = (kind: AssignmentKind) =>
    (exclusion?.assignments ?? []).filter((a) => a.kind === kind).map((a) => a.id);
  return { company: ids("company"), site: ids("site"), group: ids("group"), device: ids("device") };
}

function Form({ exclusion, onClose }: { exclusion: Exclusion | null; onClose: () => void }) {
  const save = useSaveExclusion();
  const everywhereAllowed = useAllCompanies();
  const readOnly = exclusion !== null && !exclusion.can_manage;
  const [name, setName] = useState(exclusion?.name ?? "");
  const [note, setNote] = useState(exclusion?.note ?? "");
  const [kbs, setKbs] = useState(() =>
    (exclusion?.kbs ?? []).map((kb) => `KB${String(kb)}`).join("\n"),
  );
  const [everywhere, setEverywhere] = useState(exclusion?.everywhere ?? false);
  const [assigned, setAssigned] = useState(() => assignedOf(exclusion));
  const [tried, setTried] = useState(false);
  const read = readKbs(kbs);
  const kbProblem =
    read.wrong !== null
      ? `"${read.wrong}" is not a KB number.`
      : read.kbs.length === 0
        ? "Enter at least one KB number."
        : null;
  const nowhere = !everywhere && Object.values(assigned).every((ids) => ids.length === 0);
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (readOnly || name.trim() === "" || kbProblem !== null) return;
        const kinds = ["company", "site", "group", "device"] as const;
        save.mutate(
          {
            id: exclusion?.id,
            body: {
              name,
              note,
              kbs: read.kbs,
              everywhere,
              assignments: everywhere
                ? []
                : kinds.flatMap((kind) => assigned[kind].map((id) => ({ kind, id }))),
            },
          },
          { onSuccess: onClose },
        );
      }}
    >
      <Stack gap="md">
        <SaveError error={save.error} />
        {readOnly && (
          <Alert variant="light" color="gray" icon={<IconInfoCircle aria-hidden />}>
            You can change this only with access to everything it is assigned to
            {exclusion.hidden_assignments > 0
              ? `; ${String(exclusion.hidden_assignments)} of that you cannot see`
              : ""}
            .
          </Alert>
        )}
        <TextInput
          label="Name"
          maxLength={100}
          data-autofocus
          disabled={readOnly}
          value={name}
          error={tried && name.trim() === "" ? "Enter a name." : null}
          onChange={(e) => {
            setName(e.currentTarget.value);
          }}
        />
        <Textarea
          label="Note"
          autosize
          maxLength={500}
          disabled={readOnly}
          value={note}
          onChange={(e) => {
            setNote(e.currentTarget.value);
          }}
        />
        <Textarea
          label="KB Numbers"
          description="One per line, or separated by commas, such as KB5034441. The letters may be left out."
          autosize
          minRows={3}
          maxRows={10}
          disabled={readOnly}
          value={kbs}
          error={tried ? kbProblem : null}
          onChange={(e) => {
            setKbs(e.currentTarget.value);
          }}
        />
        <Stack gap="xs">
          <Text size="sm" fw={500}>
            Assigned To
          </Text>
          <Switch
            label="All companies"
            disabled={readOnly || !everywhereAllowed}
            checked={everywhere}
            onChange={(e) => {
              setEverywhere(e.currentTarget.checked);
            }}
          />
          {!everywhere && (
            <Assignments value={assigned} onChange={setAssigned} disabled={readOnly} />
          )}
          {nowhere && !readOnly && (
            <Text size="sm" c="dimmed">
              Without an assignment it applies nowhere.
            </Text>
          )}
        </Stack>
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            {readOnly ? "Close" : "Cancel"}
          </Button>
          {!readOnly && (
            <Button type="submit" loading={save.isPending}>
              {exclusion === null ? "Add" : "Save"}
            </Button>
          )}
        </Group>
      </Stack>
    </form>
  );
}

function Assignments({
  value,
  onChange,
  disabled,
}: {
  value: Assigned;
  onChange: (value: Assigned) => void;
  disabled: boolean;
}) {
  const everywhere = useAllCompanies();
  const companies = useQuery(companiesQueryOptions);
  const sites = useQuery(sitePackagesQueryOptions());
  const groups = useQuery(groupsQueryOptions);
  const label = (kind: AssignmentKind, name: string) =>
    value[kind].length === 0 ? name : `${name} (${String(value[kind].length)})`;
  const picker = (
    kind: AssignmentKind,
    name: string,
    data: { value: string; label: string }[],
  ) => (
    <MultiSelect
      label={name}
      placeholder={value[kind].length === 0 ? "Search by name" : undefined}
      searchable
      hidePickedOptions
      limit={100}
      nothingFoundMessage="None found"
      disabled={disabled}
      data={data}
      value={value[kind]}
      onChange={(ids) => {
        onChange({ ...value, [kind]: ids });
      }}
    />
  );
  return (
    <Tabs defaultValue="company" keepMounted={false}>
      <Tabs.List>
        <Tabs.Tab value="company">{label("company", "Companies")}</Tabs.Tab>
        <Tabs.Tab value="site">{label("site", "Sites")}</Tabs.Tab>
        <Tabs.Tab value="group">{label("group", "Groups")}</Tabs.Tab>
        <Tabs.Tab value="device">{label("device", "Devices")}</Tabs.Tab>
      </Tabs.List>
      <Tabs.Panel value="company" pt="sm">
        {picker(
          "company",
          "Companies",
          (companies.data ?? [])
            .filter((c) => c.archived_at === null || value.company.includes(c.id))
            .map((c) => ({ value: c.id, label: c.name })),
        )}
      </Tabs.Panel>
      <Tabs.Panel value="site" pt="sm">
        {picker(
          "site",
          "Sites",
          (sites.data ?? []).map((s) => ({
            value: s.site_id,
            label: `${s.site_name} (${s.company_name})`,
          })),
        )}
      </Tabs.Panel>
      <Tabs.Panel value="group" pt="sm">
        {picker(
          "group",
          "Groups",
          (groups.data ?? [])
            // One of all companies reaches further than some users do.
            .filter((g) => everywhere || g.scope.kind !== "all" || value.group.includes(g.id))
            .map((g) => ({ value: g.id, label: g.name })),
        )}
      </Tabs.Panel>
      <Tabs.Panel value="device" pt="sm">
        <DevicePicker
          disabled={disabled}
          value={value.device}
          onChange={(device) => {
            onChange({ ...value, device });
          }}
        />
      </Tabs.Panel>
    </Tabs>
  );
}
