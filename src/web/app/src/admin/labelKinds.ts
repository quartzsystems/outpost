// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/** The lists of labels kept in Settings. */
export type AdminLabelKind = "type" | "status";

/** How the Settings pages name one of those lists. */
export interface LabelKindText {
  /** Page title, such as "Company Types". */
  title: string;
  /** For buttons and modal titles, such as "Type". */
  singular: string;
  /** In sentences, such as "type". */
  noun: string;
  /** What the list is for. */
  description: string;
  /** What has one, singular then plural, such as company(s). */
  holder: readonly [string, string];
  /** Header of the column counting them, such as "Companies". */
  countHeader: string;
  /** Where an archived one stops being offered, ending a sentence. */
  offered: string;
}

const COMPANY_NOTE =
  "Anyone who can create companies can also add one while filling in a company.";

export const LABEL_KIND_TEXT: Record<AdminLabelKind, LabelKindText> = {
  type: {
    title: "Company Types",
    singular: "Type",
    noun: "type",
    description: `The kinds of company to choose from, such as Client or Vendor. ${COMPANY_NOTE}`,
    holder: ["company", "companies"],
    countHeader: "Companies",
    offered: "when creating or editing companies",
  },
  status: {
    title: "Company Statuses",
    singular: "Status",
    noun: "status",
    description: `Where a company stands, such as Active or Inactive. ${COMPANY_NOTE}`,
    holder: ["company", "companies"],
    countHeader: "Companies",
    offered: "when creating or editing companies",
  },
};
