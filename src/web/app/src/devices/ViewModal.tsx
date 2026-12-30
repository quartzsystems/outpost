// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Button,
  Checkbox,
  Group,
  Modal,
  MultiSelect,
  NumberInput,
  Paper,
  ScrollArea,
  Select,
  SimpleGrid,
  Stack,
  Tabs,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { IconArrowDown, IconArrowUp, IconPlus, IconSearch, IconX } from "@tabler/icons-react";
import { useState } from "react";
import { SaveError } from "../policies/PolicyFields";
import { COLUMNS, columnOptions, type DeviceColumn } from "./columns";
import { dayOf, dayStart, isComplete, newCondition, OPERATORS, operatorsOf } from "./conditions";
import {
  useDeleteView,
  useSaveView,
  type DeviceTable,
  type OwnView,
  type ViewCondition,
  type ViewOperator,
} from "./views";

const MOST_COLUMNS = 30;
const MOST_CONDITIONS = 10;

/** What is in the window: a view of one's own, or a new one (without an id). */
export interface Editing {
  id: string | null;
  table: DeviceTable;
}

interface Actions {
  onClose: () => void;
  onSaved: (view: OwnView) => void;
  onDeleted: (id: string) => void;
  onDuplicate: (table: DeviceTable) => void;
}

/** Adds or changes a view; closed while there is nothing to edit. */
export function ViewModal({ editing, ...actions }: { editing: Editing | null } & Actions) {
  return (
    <Modal
      opened={editing !== null}
      onClose={actions.onClose}
      title={editing?.id === null ? "Add View" : "Edit View"}
      size="xl"
      centered
    >
      {editing !== null && (
        <Form key={`${editing.id ?? ""} ${editing.table.name}`} editing={editing} {...actions} />
      )}
    </Modal>
  );
}

function Form({ editing, onClose, onSaved, onDeleted, onDuplicate }: { editing: Editing } & Actions) {
  const [table, setTable] = useState(editing.table);
  const [tab, setTab] = useState<string | null>("settings");
  const [deleting, setDeleting] = useState(false);
  const save = useSaveView();
  const remove = useDeleteView();
  const { id } = editing;
  const set = (change: Partial<DeviceTable>) => {
    setTable({ ...table, ...change });
  };
  const complete = table.name.trim() !== "" && table.conditions.every(isComplete);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (complete) save.mutate({ id, body: table }, { onSuccess: onSaved });
      }}
    >
      <Stack gap="md">
        <SaveError error={save.error ?? remove.error} />
        <TextInput
          label="Name"
          required
          maxLength={100}
          data-autofocus
          value={table.name}
          onChange={(e) => {
            set({ name: e.currentTarget.value });
          }}
        />
        <Textarea
          label="Description"
          autosize
          minRows={1}
          maxRows={4}
          maxLength={500}
          value={table.description}
          onChange={(e) => {
            set({ description: e.currentTarget.value });
          }}
        />
        <Checkbox
          label="Open this view first"
          checked={table.opens_first}
          onChange={(e) => {
            set({ opens_first: e.currentTarget.checked });
          }}
        />
        <Tabs value={tab} onChange={setTab}>
          <Tabs.List>
            <Tabs.Tab value="settings">Settings</Tabs.Tab>
            <Tabs.Tab value="columns">Columns</Tabs.Tab>
            <Tabs.Tab value="conditions">Conditions</Tabs.Tab>
          </Tabs.List>
          <Tabs.Panel value="settings" pt="md">
            <Settings table={table} set={set} />
          </Tabs.Panel>
          <Tabs.Panel value="columns" pt="md">
            <Columns
              value={table.columns}
              onChange={(columns) => {
                set({ columns });
              }}
            />
          </Tabs.Panel>
          <Tabs.Panel value="conditions" pt="md">
            <Conditions
              value={table.conditions}
              onChange={(conditions) => {
                set({ conditions });
              }}
            />
          </Tabs.Panel>
        </Tabs>
        <Group justify="space-between">
          <Group gap="sm">
            {id !== null && (
              <>
                <Button
                  variant={deleting ? "filled" : "default"}
                  color={deleting ? "red" : undefined}
                  loading={remove.isPending}
                  onClick={() => {
                    if (!deleting) {
                      setDeleting(true);
                      return;
                    }
                    remove.mutate(id, {
                      onSuccess: () => {
                        onDeleted(id);
                      },
                    });
                  }}
                >
                  {deleting ? "Delete This View" : "Delete"}
                </Button>
                <Button
                  variant="default"
                  onClick={() => {
                    onDuplicate(table);
                  }}
                >
                  Duplicate
                </Button>
              </>
            )}
          </Group>
          <Group gap="sm">
            <Button variant="default" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" loading={save.isPending} disabled={!complete}>
              Save
            </Button>
          </Group>
        </Group>
      </Stack>
    </form>
  );
}

const DENSITIES = [
  { value: "compact", label: "Compact" },
  { value: "normal", label: "Normal" },
  { value: "comfortable", label: "Comfortable" },
];
const REFRESH = [
  { value: "0", label: "Off" },
  { value: "30", label: "30 seconds" },
  { value: "60", label: "1 minute" },
  { value: "300", label: "5 minutes" },
];

function Settings({
  table,
  set,
}: {
  table: DeviceTable;
  set: (change: Partial<DeviceTable>) => void;
}) {
  const select = (
    label: string,
    data: { value: string; label: string }[],
    value: string,
    onChange: (value: string) => void,
  ) => (
    <Select
      label={label}
      data={data}
      value={value}
      allowDeselect={false}
      onChange={(next) => {
        if (next !== null) onChange(next);
      }}
    />
  );
  return (
    <SimpleGrid cols={{ base: 1, sm: 2 }}>
      {select("Row density", DENSITIES, table.density, (v) => {
        set({ density: v as DeviceTable["density"] });
      })}
      {select(
        "Rows per page",
        ["25", "50", "100"].map((n) => ({ value: n, label: n })),
        String(table.rows_per_page),
        (v) => {
          set({ rows_per_page: Number(v) });
        },
      )}
      <Select
        label="Sort by"
        data={columnOptions(() => true)}
        searchable
        nothingFoundMessage="No columns found"
        allowDeselect={false}
        value={table.sort}
        onChange={(v) => {
          if (v !== null) set({ sort: v });
        }}
      />
      {select(
        "Order",
        [
          { value: "asc", label: "Ascending" },
          { value: "desc", label: "Descending" },
        ],
        table.descending ? "desc" : "asc",
        (v) => {
          set({ descending: v === "desc" });
        },
      )}
      {select("Auto refresh", REFRESH, String(table.refresh_seconds), (v) => {
        set({ refresh_seconds: Number(v) });
      })}
    </SimpleGrid>
  );
}

/** On the left the columns to choose from, on the right those chosen, in order. */
function Columns({
  value,
  onChange,
}: {
  value: DeviceColumn[];
  onChange: (columns: DeviceColumn[]) => void;
}) {
  const [search, setSearch] = useState("");
  const wanted = search.trim().toLowerCase();
  const groups = columnOptions(
    (c) =>
      COLUMNS[c].fixed !== true &&
      `${COLUMNS[c].label} ${COLUMNS[c].category}`.toLowerCase().includes(wanted),
  );
  const move = (at: number, by: number) => {
    const next = [...value];
    const [column] = next.splice(at, 1);
    if (column !== undefined) next.splice(at + by, 0, column);
    onChange(next);
  };
  return (
    <SimpleGrid cols={{ base: 1, sm: 2 }}>
      <Stack gap="sm">
        <TextInput
          aria-label="Search columns"
          placeholder="Search columns"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          value={search}
          onChange={(e) => {
            setSearch(e.currentTarget.value);
          }}
        />
        <ScrollArea h="20rem" type="auto" offsetScrollbars>
          <Stack gap="md">
            {groups.length === 0 && (
              <Text size="sm" c="dimmed">
                No columns found.
              </Text>
            )}
            {groups.map((g) => (
              <Stack key={g.group} gap="xs" role="group" aria-label={g.group}>
                <Text size="xs" fw={600} c="dimmed">
                  {g.group}
                </Text>
                {g.items.map((c) => (
                  <Checkbox
                    key={c.value}
                    label={c.label}
                    checked={value.includes(c.value)}
                    disabled={value.length >= MOST_COLUMNS && !value.includes(c.value)}
                    onChange={(e) => {
                      onChange(
                        e.currentTarget.checked
                          ? [...value, c.value]
                          : value.filter((v) => v !== c.value),
                      );
                    }}
                  />
                ))}
              </Stack>
            ))}
          </Stack>
        </ScrollArea>
      </Stack>
      <Stack gap="sm">
        <Text size="sm" c="dimmed">
          The select box, the status and the name are always first.
        </Text>
        <ScrollArea h="20rem" type="auto" offsetScrollbars>
          <Stack gap={4} component="ol" m={0} p={0} aria-label="Chosen columns">
            {value.map((c, i) => {
              const { label } = COLUMNS[c];
              return (
                <Paper key={c} component="li" withBorder px="sm" py={2} style={{ listStyle: "none" }}>
                  <Group gap={4} wrap="nowrap">
                    <Text size="sm" style={{ flex: 1 }}>
                      {label}
                    </Text>
                    <ActionIcon
                      variant="subtle"
                      color="gray"
                      aria-label={`Move ${label} up`}
                      disabled={i === 0}
                      onClick={() => {
                        move(i, -1);
                      }}
                    >
                      <IconArrowUp aria-hidden size="1rem" stroke={1.75} />
                    </ActionIcon>
                    <ActionIcon
                      variant="subtle"
                      color="gray"
                      aria-label={`Move ${label} down`}
                      disabled={i === value.length - 1}
                      onClick={() => {
                        move(i, 1);
                      }}
                    >
                      <IconArrowDown aria-hidden size="1rem" stroke={1.75} />
                    </ActionIcon>
                    <ActionIcon
                      variant="subtle"
                      color="gray"
                      aria-label={`Remove ${label}`}
                      onClick={() => {
                        onChange(value.filter((v) => v !== c));
                      }}
                    >
                      <IconX aria-hidden size="1rem" stroke={1.75} />
                    </ActionIcon>
                  </Group>
                </Paper>
              );
            })}
          </Stack>
        </ScrollArea>
      </Stack>
    </SimpleGrid>
  );
}

function Conditions({
  value,
  onChange,
}: {
  value: ViewCondition[];
  onChange: (conditions: ViewCondition[]) => void;
}) {
  const replace = (at: number, next: ViewCondition) => {
    onChange(value.map((c, i) => (i === at ? next : c)));
  };
  return (
    <Stack gap="sm">
      <Text size="sm" c="dimmed">
        {value.length === 0
          ? "Without conditions the view shows every device."
          : "The view shows the devices that meet all of these."}
      </Text>
      {value.map((c, i) => (
        <Group
          key={String(i)}
          gap="sm"
          wrap="nowrap"
          align="flex-start"
          role="group"
          aria-label={`Condition ${String(i + 1)}`}
        >
          <Select
            aria-label="Column"
            data={columnOptions(() => true)}
            searchable
            nothingFoundMessage="No columns found"
            allowDeselect={false}
            value={c.column}
            onChange={(column) => {
              if (column !== null && column !== c.column) replace(i, newCondition(column));
            }}
            flex={3}
          />
          <Select
            aria-label="Operator"
            data={operatorsOf(c.column).map((o) => ({ value: o, label: OPERATORS[o].label }))}
            allowDeselect={false}
            value={c.operator}
            onChange={(o) => {
              if (o === null) return;
              const operator: ViewOperator = o;
              // The value stays where the other operator takes the same.
              const same = OPERATORS[operator].value === OPERATORS[c.operator].value;
              replace(i, { ...c, operator, values: same ? c.values : [] });
            }}
            flex={2}
          />
          <Value
            condition={c}
            onChange={(values) => {
              replace(i, { ...c, values });
            }}
          />
          <ActionIcon
            variant="subtle"
            color="gray"
            size="input-sm"
            aria-label={`Remove condition ${String(i + 1)}`}
            onClick={() => {
              onChange(value.filter((_, at) => at !== i));
            }}
          >
            <IconX aria-hidden size="1rem" stroke={1.75} />
          </ActionIcon>
        </Group>
      ))}
      <Group>
        <Button
          variant="default"
          leftSection={<IconPlus aria-hidden size="1rem" />}
          disabled={value.length >= MOST_CONDITIONS}
          onClick={() => {
            onChange([...value, newCondition("name")]);
          }}
        >
          Add Condition
        </Button>
      </Group>
    </Stack>
  );
}

/** The field for a condition's value, if it takes one. */
function Value({
  condition: c,
  onChange,
}: {
  condition: ViewCondition;
  onChange: (values: string[]) => void;
}) {
  const { kind } = COLUMNS[c.column];
  const first = c.values[0] ?? "";
  const one = (text: string) => {
    onChange(text === "" ? [] : [text]);
  };
  switch (OPERATORS[c.operator].value) {
    case "none":
      return <Text style={{ flex: 3 }} />;
    case "text":
      return (
        <TextInput
          aria-label="Value"
          maxLength={200}
          value={first}
          onChange={(e) => {
            one(e.currentTarget.value);
          }}
          flex={3}
        />
      );
    case "number":
      return (
        <NumberInput
          aria-label="Value"
          suffix={kind.of === "number" && kind.unit !== undefined ? ` ${kind.unit}` : undefined}
          min={0}
          value={first}
          onChange={(n) => {
            one(String(n));
          }}
          flex={3}
        />
      );
    case "whole":
      return (
        <NumberInput
          aria-label="Value"
          suffix={c.operator === "last_hours" ? " hours" : " days"}
          min={1}
          max={c.operator === "last_hours" ? 87_600 : 3650}
          allowDecimal={false}
          value={first}
          onChange={(n) => {
            one(String(n));
          }}
          flex={3}
        />
      );
    case "date":
      return (
        <TextInput
          type="date"
          aria-label="Value"
          min="1970-01-01"
          value={dayOf(first)}
          onChange={(e) => {
            one(dayStart(e.currentTarget.value));
          }}
          flex={3}
        />
      );
    case "choices":
      return (
        <MultiSelect
          aria-label="Value"
          data={kind.of === "choice" ? kind.choices : []}
          value={c.values}
          onChange={onChange}
          flex={3}
        />
      );
  }
}
