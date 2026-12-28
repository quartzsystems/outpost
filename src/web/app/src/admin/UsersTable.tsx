// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Badge, Group, Text, Tooltip } from "@mantine/core";
import { IconPencil, IconTrash } from "@tabler/icons-react";
import { Link } from "@tanstack/react-router";
import { useCan, useCurrentUser } from "../auth/guards";
import { displayName } from "../auth/displayName";
import type { User } from "../auth/session";
import { DataTable, type Column } from "../components/DataTable";
import { UserAvatar } from "../components/UserAvatar";
import type { Group as UserGroup } from "./groupsQueries";
import { namesSummary } from "./options";
import type { Company } from "./companiesQuery";
import { BUILT_IN_ROLES } from "./roles";
import type { Roles } from "./rolesQueries";

const LAST_LOGIN = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

const LOCKED = "Only administrators can change administrators";

/** Shown where Outpost has nothing to show yet. */
function None() {
  return (
    <Text span size="sm" c="dimmed">
      —
    </Text>
  );
}

interface Props {
  users: readonly User[];
  roles: Roles;
  groups: readonly UserGroup[];
  companies: readonly Company[];
  onDelete: (user: User) => void;
}

export function UsersTable({ users, roles, groups, companies, onDelete }: Props) {
  const me = useCurrentUser();
  const canManageAdmins = useCan("administrators.manage");
  const groupById = new Map(groups.map((g) => [g.id, g]));
  const orgName = new Map(companies.map((o) => [o.id, o.name]));
  const roleLabel = (user: User) =>
    user.role === "custom"
      ? (roles.custom.find((r) => r.id === user.custom_role_id)?.name ?? "Custom role")
      : BUILT_IN_ROLES[user.role].label;
  /** Companies given directly and through groups, by name. */
  const companyNames = (user: User) => {
    const ids = new Set(user.company_ids);
    for (const id of user.group_ids) {
      for (const company of groupById.get(id)?.company_ids ?? []) ids.add(company);
    }
    return [...ids].map((id) => orgName.get(id) ?? "Company you cannot access").sort();
  };
  const groupNames = (user: User) => user.group_ids.flatMap((id) => groupById.get(id)?.name ?? []);
  const companiesText = (user: User) =>
    user.role === "admin" || user.all_companies ? "All Companies" : companyNames(user).join(", ");

  const columns: Column<User>[] = [
    {
      key: "name",
      header: "Name",
      sortValue: displayName,
      render: (user) => (
        <Group gap="sm" wrap="nowrap">
          <UserAvatar user={user} size="sm" />
          <Text size="sm" fw={500} truncate>
            {displayName(user)}
          </Text>
        </Group>
      ),
    },
    { key: "email", header: "Email", sortValue: (u) => u.email, render: (u) => u.email },
    { key: "role", header: "Role", sortValue: roleLabel, render: roleLabel },
    {
      key: "groups",
      header: "Groups",
      sortValue: (u) => groupNames(u).join(", "),
      render: (user) => {
        const names = groupNames(user);
        return names.length === 0 ? (
          <None />
        ) : (
          <Tooltip label={names.join(", ")} disabled={names.length <= 2}>
            <Text span size="sm">
              {namesSummary(names)}
            </Text>
          </Tooltip>
        );
      },
    },
    {
      key: "companies",
      header: "Companies",
      sortValue: companiesText,
      render: (user) => {
        if (user.role === "admin" || user.all_companies) return "All Companies";
        const companies = companyNames(user);
        return companies.length === 0 ? (
          <Text span size="sm" c="dimmed">
            None
          </Text>
        ) : (
          <Tooltip label={companies.join(", ")} disabled={companies.length <= 2} multiline maw="20rem">
            <Text span size="sm">
              {namesSummary(companies)}
            </Text>
          </Tooltip>
        );
      },
    },
    {
      key: "mfa",
      header: "MFA",
      sortValue: (u) => (u.mfa_enabled ? "On" : "Off"),
      render: (user) =>
        user.mfa_enabled ? (
          <Badge color="teal" variant="light" size="sm">
            On
          </Badge>
        ) : (
          <Text span size="sm" c="dimmed">
            Off
          </Text>
        ),
    },
    {
      key: "last_login",
      header: "Last Login",
      sortValue: (u) => (u.last_login_at === null ? 0 : Date.parse(u.last_login_at)),
      render: (user) =>
        user.last_login_at === null ? (
          <Text span size="sm" c="dimmed">
            Never
          </Text>
        ) : (
          LAST_LOGIN.format(new Date(user.last_login_at))
        ),
    },
    {
      key: "actions",
      header: "Actions",
      align: "right",
      render: (user) => {
        const name = displayName(user);
        const isMe = user.id === me.id;
        const locked = user.role === "admin" && !canManageAdmins;
        return (
          <Group gap={4} justify="flex-end" wrap="nowrap">
            <Tooltip label={locked ? LOCKED : "Edit"} openDelay={locked ? 0 : 400}>
              <ActionIcon
                variant="subtle"
                color="gray"
                aria-label={`Edit ${name}`}
                disabled={locked}
                renderRoot={(props) =>
                  locked ? (
                    <button type="button" {...props} />
                  ) : (
                    <Link
                      to="/settings/users/$shortId/edit"
                      params={{ shortId: String(user.short_id) }}
                      {...props}
                    />
                  )
                }
              >
                <IconPencil aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            </Tooltip>
            <Tooltip
              label={isMe ? "You cannot delete your own account" : locked ? LOCKED : "Delete"}
              openDelay={isMe || locked ? 0 : 400}
            >
              <ActionIcon
                variant="subtle"
                color="red"
                aria-label={`Delete ${name}`}
                disabled={isMe || locked}
                onClick={() => {
                  onDelete(user);
                }}
              >
                <IconTrash aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            </Tooltip>
          </Group>
        );
      },
    },
  ];

  return (
    <DataTable
      id="users"
      label="Users"
      columns={columns}
      rows={users}
      rowKey={(u) => u.id}
      minWidth="56rem"
    />
  );
}
