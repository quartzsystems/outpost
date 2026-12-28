// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/** The lists of labels kept in Admin. */
export type AdminLabelKind = "type" | "status";

/** How the Admin pages name one of those lists. */
export interface LabelKindText {
  /** Page title, such as "Organization Types". */
  title: string;
  /** For buttons and modal titles, such as "Type". */
  singular: string;
  /** In sentences, such as "type". */
  noun: string;
  /** What the list is for. */
  description: string;
  /** What has one, singular then plural, such as organization(s). */
  holder: readonly [string, string];
  /** Header of the column counting them, such as "Organizations". */
  countHeader: string;
  /** Where an archived one stops being offered, ending a sentence. */
  offered: string;
}

const ORGANIZATION_NOTE =
  "Anyone who can create organizations can also add one while filling in an organization.";

export const LABEL_KIND_TEXT: Record<AdminLabelKind, LabelKindText> = {
  type: {
    title: "Organization Types",
    singular: "Type",
    noun: "type",
    description: `The kinds of organization to choose from, such as Client or Vendor. ${ORGANIZATION_NOTE}`,
    holder: ["organization", "organizations"],
    countHeader: "Organizations",
    offered: "when creating or editing organizations",
  },
  status: {
    title: "Organization Statuses",
    singular: "Status",
    noun: "status",
    description: `Where an organization stands, such as Active or Inactive. ${ORGANIZATION_NOTE}`,
    holder: ["organization", "organizations"],
    countHeader: "Organizations",
    offered: "when creating or editing organizations",
  },
};
