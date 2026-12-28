// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Badge,
  Button,
  Group,
  Modal,
  Paper,
  Select,
  Stack,
  Switch,
  Text,
  TextInput,
  Title,
} from "@mantine/core";
import { IconPencil, IconPlus, IconTrash } from "@tabler/icons-react";
import { useState } from "react";
import type { TaskParameter } from "./queries";
import { NAME } from "./variables";

const KIND: Record<TaskParameter["kind"], string> = {
  text: "Text",
  number: "Number",
  yes_no: "Yes/No",
};

const NEW: TaskParameter = {
  name: "",
  label: "",
  kind: "text",
  default: null,
  required: false,
  secret: false,
};

/** What whoever runs a Script Editor task fills in. */
export function ParametersPanel({
  parameters,
  onChange,
  readOnly,
  problems,
}: {
  parameters: readonly TaskParameter[];
  onChange: (parameters: TaskParameter[]) => void;
  readOnly: boolean;
  /** What the server had against them, by their place in the list. */
  problems: ReadonlyMap<number, readonly string[]>;
}) {
  const [editing, setEditing] = useState<number | "new" | null>(null);
  return (
    <Paper withBorder p="md" component="section" aria-label="Parameters">
      <Stack gap="sm">
        <Group justify="space-between">
          <Title order={2} size="h4">
            Parameters
          </Title>
          {!readOnly && (
            <Button
              variant="default"
              size="xs"
              leftSection={<IconPlus aria-hidden size="1rem" />}
              onClick={() => {
                setEditing("new");
              }}
            >
              Add Parameter
            </Button>
          )}
        </Group>
        {parameters.length === 0 && (
          <Text size="sm" c="dimmed">
            None. A parameter is filled in by whoever runs the task, and rows refer to it as @name@.
          </Text>
        )}
        {parameters.map((p, i) => (
          <Stack key={i} gap={2}>
            <Group gap="xs" wrap="nowrap">
              <Text size="sm" fw={500} ff="monospace">
                {p.name}
              </Text>
              <Text size="sm" c="dimmed" truncate style={{ flex: 1 }}>
                {[
                  KIND[p.kind],
                  ...(p.label === "" ? [] : [p.label]),
                  ...(p.default === null ? [] : [`default ${p.default.value}`]),
                ].join(", ")}
              </Text>
              {p.required && (
                <Badge variant="light" size="sm">
                  Required
                </Badge>
              )}
              {p.secret && (
                <Badge variant="light" color="orange" size="sm">
                  Secret
                </Badge>
              )}
              {!readOnly && (
                <Group gap={2} wrap="nowrap">
                  <ActionIcon
                    variant="subtle"
                    color="gray"
                    aria-label={`Edit ${p.name}`}
                    onClick={() => {
                      setEditing(i);
                    }}
                  >
                    <IconPencil aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                  <ActionIcon
                    variant="subtle"
                    color="red"
                    aria-label={`Remove ${p.name}`}
                    onClick={() => {
                      onChange(parameters.filter((_, j) => j !== i));
                    }}
                  >
                    <IconTrash aria-hidden size="1rem" stroke={1.75} />
                  </ActionIcon>
                </Group>
              )}
            </Group>
            {(problems.get(i) ?? []).map((text) => (
              <Text key={text} size="sm" c="var(--mantine-color-error)">
                {text}
              </Text>
            ))}
          </Stack>
        ))}
      </Stack>
      <Modal
        opened={editing !== null}
        onClose={() => {
          setEditing(null);
        }}
        title={editing === "new" ? "Add Parameter" : "Edit Parameter"}
        centered
      >
        {editing !== null && (
          <Fields
            given={editing === "new" ? NEW : (parameters[editing] ?? NEW)}
            taken={parameters.filter((_, i) => i !== editing).map((p) => p.name.toLowerCase())}
            adding={editing === "new"}
            onClose={() => {
              setEditing(null);
            }}
            onDone={(p) => {
              onChange(
                editing === "new"
                  ? [...parameters, p]
                  : parameters.map((old, i) => (i === editing ? p : old)),
              );
              setEditing(null);
            }}
          />
        )}
      </Modal>
    </Paper>
  );
}

function Fields({
  given,
  taken,
  adding,
  onClose,
  onDone,
}: {
  given: TaskParameter;
  taken: readonly string[];
  adding: boolean;
  onClose: () => void;
  onDone: (parameter: TaskParameter) => void;
}) {
  const [p, setP] = useState(given);
  const [tried, setTried] = useState(false);
  const value = p.default?.value ?? "";
  const nameProblem = !NAME.test(p.name)
    ? "Enter letters, digits and underscores, not beginning with a digit."
    : taken.includes(p.name.toLowerCase())
      ? "There is one with this name."
      : null;
  const valueProblem =
    p.kind === "number" && value !== "" && !Number.isFinite(Number(value))
      ? "Enter a number."
      : null;
  const set = (by: Partial<TaskParameter>) => {
    setP((old) => ({ ...old, ...by }));
  };
  const setDefault = (text: string) => {
    set({ default: text === "" ? null : { source: "typed", value: text } });
  };
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        e.stopPropagation();
        setTried(true);
        if (nameProblem === null && valueProblem === null) onDone(p);
      }}
    >
      <Stack gap="sm">
        <TextInput
          label="Name"
          description="Rows refer to it as @name@."
          data-autofocus
          maxLength={64}
          value={p.name}
          error={tried ? nameProblem : null}
          onChange={(e) => {
            set({ name: e.currentTarget.value.trim() });
          }}
        />
        <TextInput
          label="Label"
          description="Shown to whoever runs the task. The name if left empty."
          maxLength={100}
          value={p.label}
          onChange={(e) => {
            set({ label: e.currentTarget.value });
          }}
        />
        <Select
          label="Kind"
          allowDeselect={false}
          data={Object.entries(KIND).map(([v, label]) => ({
            value: v as TaskParameter["kind"],
            label,
          }))}
          value={p.kind}
          onChange={(kind) => {
            if (kind !== null) set({ kind, default: null });
          }}
        />
        {!p.secret &&
          (p.kind === "yes_no" ? (
            <Select
              label="Default"
              clearable
              data={[
                { value: "yes", label: "Yes" },
                { value: "no", label: "No" },
              ]}
              value={value === "" ? null : value}
              onChange={(v) => {
                setDefault(v ?? "");
              }}
            />
          ) : (
            <TextInput
              label="Default"
              error={tried ? valueProblem : null}
              value={value}
              onChange={(e) => {
                setDefault(e.currentTarget.value);
              }}
            />
          ))}
        <Switch
          label="Required"
          checked={p.required}
          onChange={(e) => {
            set({ required: e.currentTarget.checked });
          }}
        />
        <Switch
          label="Secret"
          description="Shown as dots everywhere, left out of the output, and deleted once the run or schedule that holds it ends. It has no default."
          checked={p.secret}
          onChange={(e) => {
            const secret = e.currentTarget.checked;
            set({ secret, ...(secret ? { default: null } : {}) });
          }}
        />
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit">{adding ? "Add" : "Done"}</Button>
        </Group>
      </Stack>
    </form>
  );
}
