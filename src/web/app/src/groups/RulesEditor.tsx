// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Alert,
  Anchor,
  Button,
  Group,
  NumberInput,
  Paper,
  SegmentedControl,
  Select,
  SimpleGrid,
  Stack,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import { IconAlertCircle, IconPlus, IconX } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { companiesQueryOptions } from "../admin/companiesQuery";
import type { Schemas } from "../api/client";
import { StatusDot } from "../devices/StatusDot";
import { devicesText } from "../jobs/words";
import { packagesQueryOptions } from "../packages/queries";
import { policiesQueryOptions } from "../policies/queries";
import { groupPreviewQueryOptions, groupsQueryOptions, type GroupScope } from "./queries";
import {
  FIELDS,
  newDraft,
  newDraftGroup,
  rulesOf,
  type Draft,
  type DraftRules,
  type Field,
  type ValueKind,
} from "./rules";
import { useSiteOptions } from "./ScopeFields";

const MAX_CONDITIONS = 50;

interface Option {
  value: string;
  label: string;
}

/** What can be chosen for each kind of value. */
type Options = Partial<Record<ValueKind, Option[]>>;

const named = (all: readonly { id: string; name: string }[] | undefined): Option[] =>
  (all ?? []).map((x) => ({ value: x.id, label: x.name }));

function useOptions(value: DraftRules, own: string | undefined): Options {
  const used = new Set(
    [...value.conditions, ...value.groups.flatMap((g) => g.conditions)].map(
      (c) => FIELDS[c.field].value,
    ),
  );
  const companies = useQuery({ ...companiesQueryOptions, enabled: used.has("company") });
  const sites = useSiteOptions(used.has("site"));
  const policies = useQuery({ ...policiesQueryOptions, enabled: used.has("policy") });
  const packages = useQuery({ ...packagesQueryOptions, enabled: used.has("package") });
  const groups = useQuery({ ...groupsQueryOptions, enabled: used.has("group") });
  return {
    company: named(companies.data?.filter((c) => c.archived_at === null)),
    site: sites,
    policy: named(policies.data?.filter((p) => p.kind !== "endpoint")),
    package: named(packages.data),
    group: named(groups.data?.filter((g) => g.id !== own)),
    system: [
      { value: "windows", label: "Windows" },
      { value: "macos", label: "macOS" },
      { value: "linux", label: "Linux" },
    ],
    device_type: [
      { value: "desktop", label: "Desktop" },
      { value: "server", label: "Server or Hypervisor" },
      { value: "hypervisor", label: "Hypervisor" },
    ],
  };
}

/** The conditions of a dynamic group, and beside them what they match now. */
export function RulesEditor({
  value,
  onChange,
  scope,
  own,
  names = [],
  disabled = false,
}: {
  value: DraftRules;
  onChange: (value: DraftRules) => void;
  /** Null while it is still to be chosen. */
  scope: GroupScope | null;
  /** The group's own id, which its rules cannot name. */
  own?: string;
  /** Names of what the rules name. */
  names?: readonly Schemas["RuleName"][];
  disabled?: boolean;
}) {
  const options = useOptions(value, own);
  const count =
    value.conditions.length + value.groups.reduce((n, g) => n + g.conditions.length, 0);
  const full = count >= MAX_CONDITIONS;
  const rows = (drafts: readonly Draft[], set: (drafts: Draft[]) => void) =>
    drafts.map((d) => (
      <Condition
        key={d.key}
        value={d}
        options={options}
        names={names}
        disabled={disabled}
        onChange={(next) => {
          set(drafts.map((x) => (x.key === d.key ? next : x)));
        }}
        onRemove={() => {
          set(drafts.filter((x) => x.key !== d.key));
        }}
      />
    ));
  return (
    <SimpleGrid cols={{ base: 1, lg: 2 }} spacing="lg">
      <Stack gap="sm">
        <MatchControl
          label="Devices match"
          value={value.match}
          disabled={disabled}
          onChange={(match) => {
            onChange({ ...value, match });
          }}
        />
        {rows(value.conditions, (conditions) => {
          onChange({ ...value, conditions });
        })}
        {value.groups.map((g, i) => {
          const set = (next: typeof g) => {
            onChange({ ...value, groups: value.groups.map((x) => (x.key === g.key ? next : x)) });
          };
          return (
            <Paper
              key={g.key}
              withBorder
              p="sm"
              component="section"
              aria-label={`Condition group ${String(i + 1)}`}
            >
              <Stack gap="sm">
                <Group justify="space-between" wrap="nowrap">
                  <MatchControl
                    label="Of these"
                    value={g.match}
                    disabled={disabled}
                    onChange={(match) => {
                      set({ ...g, match });
                    }}
                  />
                  {!disabled && (
                    <Remove
                      label="Remove condition group"
                      onClick={() => {
                        onChange({
                          ...value,
                          groups: value.groups.filter((x) => x.key !== g.key),
                        });
                      }}
                    />
                  )}
                </Group>
                {rows(g.conditions, (conditions) => {
                  set({ ...g, conditions });
                })}
                {!disabled && (
                  <Add
                    disabled={full}
                    onClick={() => {
                      set({ ...g, conditions: [...g.conditions, newDraft()] });
                    }}
                  >
                    Add Condition to Group
                  </Add>
                )}
              </Stack>
            </Paper>
          );
        })}
        {!disabled && (
          <Group gap="sm">
            <Add
              disabled={full}
              onClick={() => {
                onChange({ ...value, conditions: [...value.conditions, newDraft()] });
              }}
            >
              Add Condition
            </Add>
            <Add
              disabled={full}
              onClick={() => {
                onChange({ ...value, groups: [...value.groups, newDraftGroup()] });
              }}
            >
              Add Condition Group
            </Add>
          </Group>
        )}
      </Stack>
      <Preview scope={scope} value={value} />
    </SimpleGrid>
  );
}

function Add({
  children,
  ...rest
}: {
  children: ReactNode;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      variant="default"
      size="xs"
      w="fit-content"
      leftSection={<IconPlus aria-hidden size="1rem" />}
      {...rest}
    >
      {children}
    </Button>
  );
}

function Remove({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <ActionIcon variant="subtle" color="gray" aria-label={label} onClick={onClick}>
      <IconX aria-hidden size="1rem" />
    </ActionIcon>
  );
}

function MatchControl({
  label,
  value,
  disabled,
  onChange,
}: {
  label: string;
  value: "all" | "any";
  disabled: boolean;
  onChange: (match: "all" | "any") => void;
}) {
  return (
    <Group gap="xs">
      <Text size="sm">{label}</Text>
      <SegmentedControl
        size="xs"
        aria-label={label}
        disabled={disabled}
        data={[
          { value: "all", label: "All" },
          { value: "any", label: "Any" },
        ]}
        value={value}
        onChange={onChange}
      />
      <Text size="sm">conditions</Text>
    </Group>
  );
}

const FIELD_OPTIONS = Object.entries(FIELDS).map(([value, f]) => ({ value, label: f.label }));

function Condition({
  value: d,
  options,
  names,
  disabled,
  onChange,
  onRemove,
}: {
  value: Draft;
  options: Options;
  names: readonly Schemas["RuleName"][];
  disabled: boolean;
  onChange: (value: Draft) => void;
  onRemove: () => void;
}) {
  const info = FIELDS[d.field];
  return (
    <Group gap="xs" wrap="nowrap" align="flex-start" role="group" aria-label="Condition">
      <Group gap="xs" style={{ flex: 1 }}>
        <Select
          aria-label="Field"
          w="11rem"
          searchable
          allowDeselect={false}
          disabled={disabled}
          data={FIELD_OPTIONS}
          value={d.field}
          onChange={(field) => {
            if (field !== null && field !== d.field) {
              onChange({ ...newDraft(field as Field), key: d.key });
            }
          }}
        />
        <Select
          aria-label="Operator"
          w="10rem"
          allowDeselect={false}
          disabled={disabled}
          data={[...info.ops]}
          value={d.op}
          onChange={(op) => {
            if (op !== null) onChange({ ...d, op });
          }}
        />
        <Value value={d} options={options} names={names} disabled={disabled} onChange={onChange} />
      </Group>
      {!disabled && <Remove label="Remove condition" onClick={onRemove} />}
    </Group>
  );
}

function Value({
  value: d,
  options,
  names,
  disabled,
  onChange,
}: {
  value: Draft;
  options: Options;
  names: readonly Schemas["RuleName"][];
  disabled: boolean;
  onChange: (value: Draft) => void;
}) {
  const info = FIELDS[d.field];
  const choices = options[info.value];
  if (info.value === "none") return null;
  if (choices !== undefined) {
    // One that is gone, or that the user cannot access, still shows.
    const known = d.value === "" || choices.some((o) => o.value === d.value);
    const label = names.find((n) => n.id === d.value)?.name ?? "Not available";
    return (
      <Select
        aria-label="Value"
        w="14rem"
        placeholder="Choose"
        searchable
        allowDeselect={false}
        disabled={disabled}
        data={known ? choices : [...choices, { value: d.value, label }]}
        value={d.value === "" ? null : d.value}
        onChange={(value) => {
          onChange({ ...d, value: value ?? "" });
        }}
      />
    );
  }
  if (info.value === "number") {
    return (
      <NumberInput
        aria-label="Value"
        w="8rem"
        min={1}
        max={info.max}
        allowDecimal={false}
        allowNegative={false}
        disabled={disabled}
        suffix={` ${info.unit ?? ""}`}
        value={d.value}
        onChange={(value) => {
          onChange({ ...d, value: String(value) });
        }}
      />
    );
  }
  const text = (
    <TextInput
      aria-label={info.value === "software" ? "Software name" : "Value"}
      w="14rem"
      maxLength={200}
      disabled={disabled}
      value={d.value}
      onChange={(e) => {
        onChange({ ...d, value: e.currentTarget.value });
      }}
    />
  );
  if (info.value !== "software") return text;
  return (
    <>
      <Select
        aria-label="Name"
        w="10rem"
        allowDeselect={false}
        disabled={disabled}
        data={[
          { value: "contains", label: "name contains" },
          { value: "is", label: "name is" },
        ]}
        value={d.nameOp}
        onChange={(nameOp) => {
          if (nameOp !== null) onChange({ ...d, nameOp });
        }}
      />
      {text}
      {d.op === "has" && (
        <Select
          aria-label="Version"
          w="11rem"
          allowDeselect={false}
          disabled={disabled}
          data={[
            { value: "any", label: "in any version" },
            { value: "is", label: "version is" },
            { value: "at_least", label: "version is at least" },
            { value: "below", label: "version is below" },
          ]}
          value={d.versionOp}
          onChange={(versionOp) => {
            if (versionOp !== null) onChange({ ...d, versionOp });
          }}
        />
      )}
      {d.op === "has" && d.versionOp !== "any" && (
        <TextInput
          aria-label="Version number"
          w="8rem"
          maxLength={200}
          disabled={disabled}
          value={d.version}
          onChange={(e) => {
            onChange({ ...d, version: e.currentTarget.value });
          }}
        />
      )}
    </>
  );
}

function Preview({ scope, value }: { scope: GroupScope | null; value: DraftRules }) {
  // As text, so that a value typed twice is the same.
  const rules = rulesOf(value);
  const wanted = scope === null || rules === null ? null : JSON.stringify({ scope, rules });
  const [settled] = useDebouncedValue(wanted, 300);
  const asked = JSON.parse(settled ?? "null") as {
    scope: GroupScope;
    rules: NonNullable<typeof rules>;
  } | null;
  return (
    <Paper withBorder p="md" component="section" aria-label="Matching Devices">
      <Stack gap="xs">
        <Title order={3} size="h5">
          Matching Devices
        </Title>
        {wanted === null || asked === null ? (
          <Text size="sm" c="dimmed">
            {scope === null
              ? "Choose the scope to see which devices match."
              : "Complete every condition to see which devices match."}
          </Text>
        ) : (
          <Matches scope={asked.scope} rules={asked.rules} />
        )}
      </Stack>
    </Paper>
  );
}

function Matches({ scope, rules }: Parameters<typeof matchesOf>[0]) {
  const preview = useQuery(matchesOf({ scope, rules }));
  if (preview.error !== null) {
    return (
      <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
        {preview.error.message}
      </Alert>
    );
  }
  if (preview.data === undefined) {
    return (
      <Text size="sm" c="dimmed">
        Looking…
      </Text>
    );
  }
  const { matching, items } = preview.data;
  return (
    <>
      <Text size="sm" fw={500} aria-live="polite">
        {devicesText(matching)}
      </Text>
      {items.map((d) => (
        <Group key={d.id} gap="xs" wrap="nowrap">
          <StatusDot agent={d.agents.rmm} alerts={d.alerts.open} />
          <Anchor
            size="sm"
            truncate
            renderRoot={(props) => (
              <Link to="/devices/$shortId" params={{ shortId: String(d.short_id) }} {...props} />
            )}
          >
            {d.name}
          </Anchor>
          <Text size="sm" c="dimmed" truncate>
            {d.company.name}, {d.site.name}
          </Text>
        </Group>
      ))}
      {matching > items.length && (
        <Text size="sm" c="dimmed">
          And {matching - items.length} more.
        </Text>
      )}
    </>
  );
}

const matchesOf = ({
  scope,
  rules,
}: {
  scope: GroupScope;
  rules: Schemas["GroupRules"];
}) => groupPreviewQueryOptions(scope, rules);
