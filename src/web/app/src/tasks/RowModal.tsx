// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Alert,
  Button,
  Code,
  Divider,
  Group,
  Modal,
  NumberInput,
  SegmentedControl,
  Stack,
  Switch,
  Text,
  TextInput,
} from "@mantine/core";
import { IconInfoCircle } from "@tabler/icons-react";
import { useRef, useState } from "react";
import { CodeEditor, type CodeEditorHandle } from "./CodeEditor";
import { ConditionFields } from "./ConditionFields";
import { DurationInput } from "./DurationInput";
import type { Row, Shell, Step } from "./rows";
import { ValueInput } from "./ValueInput";
import { VariableMenu } from "./VariableMenu";
import { NAME, type Variables } from "./variables";
import { SHELL } from "./words";

const MAX_TIMEOUT = 24 * 60 * 60;

/** How a script reads a variable, which it gets as an environment variable. */
const READS: Record<Shell, (name: string) => string> = {
  powershell: (name) => `$env:OUTPOST_${name.toUpperCase()}`,
  batch: (name) => `%OUTPOST_${name.toUpperCase()}%`,
  bash: (name) => `"$OUTPOST_${name.toUpperCase()}"`,
};

const SETS: Record<Shell, string> = {
  powershell: 'Write-Output "::outpost set free_gb=$free"',
  batch: "echo ::outpost set free_gb=%free%",
  bash: 'echo "::outpost set free_gb=$free"',
};

const KIND: Record<Exclude<Step["kind"], "run" | "if">, string> = {
  set_variable: "Set Variable",
  log: "Log",
  wait: "Wait",
  end_task: "End Task",
  loop: "Loop",
};

function kindOf({ step }: Row): string {
  if (step.kind === "run") return SHELL[step.shell];
  if (step.kind === "if") return step.otherwise === null ? "If/Then" : "If/Then/Else";
  return KIND[step.kind];
}

/** What is wrong with the settings themselves; the server checks the rest. */
function problemOf({ step }: Row): string | null {
  const nameProblem = (name: string) =>
    NAME.test(name)
      ? null
      : "Enter a name of letters, digits and underscores that does not begin with a digit.";
  const conditions =
    step.kind === "if"
      ? step.condition
      : step.kind === "loop" && step.repeat.kind === "while"
        ? step.repeat.condition
        : null;
  if (conditions?.tests.some((t) => t.variable === "") === true) return "Choose a variable.";
  switch (step.kind) {
    case "run":
      if (step.script.trim() === "") return "Enter a script.";
      if (step.timeout !== null && (step.timeout < 1 || step.timeout > MAX_TIMEOUT)) {
        return "Enter a timeout of 1 second to 24 hours, or none.";
      }
      return step.save_output_to === null ? null : nameProblem(step.save_output_to);
    case "set_variable":
      return nameProblem(step.variable);
    case "log":
      return step.text.trim() === "" ? "Enter the text to write." : null;
    case "wait":
      return step.seconds < 1 || step.seconds > MAX_TIMEOUT
        ? "Enter a time of 1 second to 24 hours."
        : null;
    case "loop":
      return step.repeat.kind === "times" && (step.repeat.times < 1 || step.repeat.times > 1000)
        ? "Enter a number from 1 to 1,000."
        : null;
    default:
      return null;
  }
}

interface Props {
  /** The row to edit, or null while closed. */
  row: Row | null;
  adding: boolean;
  /** What the server had against it. */
  problems: readonly string[];
  variables: Variables;
  readOnly: boolean;
  onClose: () => void;
  onDone: (row: Row) => void;
}

/** The settings of a row, those of the rows inside it left alone. */
export function RowModal({ row, adding, onClose, ...rest }: Props) {
  return (
    <Modal
      opened={row !== null}
      onClose={onClose}
      title={row === null ? "" : `${adding ? "Add" : rest.readOnly ? "" : "Edit"} ${kindOf(row)}`.trim()}
      size={row?.step.kind === "run" ? "60rem" : "46rem"}
      centered
      closeOnClickOutside={false}
    >
      {row !== null && <Fields key={row.id} row={row} adding={adding} onClose={onClose} {...rest} />}
    </Modal>
  );
}

function Fields({
  row: given,
  adding,
  problems,
  variables,
  readOnly,
  onClose,
  onDone,
}: Props & { row: Row }) {
  const [row, setRow] = useState(given);
  const [tried, setTried] = useState(false);
  const problem = problemOf(row);
  const setStep = (step: Step) => {
    setRow((r) => ({ ...r, step }));
  };
  const isLogic = row.step.kind === "if" || row.step.kind === "loop";

  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        // The page around the dialog has a form of its own.
        e.stopPropagation();
        setTried(true);
        if (problem === null) onDone(row);
      }}
    >
      <Stack gap="md">
        {problems.length > 0 && (
          <Alert color="red" variant="light" icon={<IconInfoCircle aria-hidden />}>
            {problems.join(" ")}
          </Alert>
        )}
        <StepFields step={row.step} onChange={setStep} variables={variables} readOnly={readOnly} />
        <Divider />
        <TextInput
          label="Name"
          description="Shown in the list in place of what the row does. Optional."
          maxLength={100}
          readOnly={readOnly}
          value={row.name}
          onChange={(e) => {
            const name = e.currentTarget.value;
            setRow((r) => ({ ...r, name }));
          }}
        />
        {!isLogic && (
          <Stack gap={4}>
            <Text size="sm" fw={500}>
              On Failure
            </Text>
            <SegmentedControl
              aria-label="On failure"
              w="fit-content"
              disabled={readOnly}
              data={[
                { value: "fail", label: "Fail the task" },
                { value: "continue", label: "Continue" },
              ]}
              value={row.on_failure}
              onChange={(on_failure) => {
                setRow((r) => ({ ...r, on_failure }));
              }}
            />
          </Stack>
        )}
        <Switch
          label="Enabled"
          description="A row that is not is skipped, with everything in it."
          disabled={readOnly}
          checked={row.enabled}
          onChange={(e) => {
            const enabled = e.currentTarget.checked;
            setRow((r) => ({ ...r, enabled }));
          }}
        />
        {tried && problem !== null && (
          <Text size="sm" c="var(--mantine-color-error)" role="alert">
            {problem}
          </Text>
        )}
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            {readOnly ? "Close" : "Cancel"}
          </Button>
          {!readOnly && <Button type="submit">{adding ? "Add" : "Done"}</Button>}
        </Group>
      </Stack>
    </form>
  );
}

function StepFields({
  step,
  onChange,
  variables,
  readOnly,
}: {
  step: Step;
  onChange: (step: Step) => void;
  variables: Variables;
  readOnly: boolean;
}) {
  switch (step.kind) {
    case "run":
      return <RunFields step={step} onChange={onChange} variables={variables} readOnly={readOnly} />;
    case "set_variable":
      return (
        <>
          <TextInput
            label="Variable"
            description="Letters, digits and underscores. Later rows refer to it as @name@."
            data-autofocus
            readOnly={readOnly}
            value={step.variable}
            onChange={(e) => {
              onChange({ ...step, variable: e.currentTarget.value });
            }}
          />
          <ValueInput
            label="Value"
            variables={variables}
            readOnly={readOnly}
            value={step.value}
            onValueChange={(value) => {
              onChange({ ...step, value });
            }}
          />
        </>
      );
    case "log":
      return (
        <ValueInput
          label="Text"
          description="Written to the run's output."
          data-autofocus
          variables={variables}
          readOnly={readOnly}
          value={step.text}
          onValueChange={(text) => {
            onChange({ ...step, text });
          }}
        />
      );
    case "wait":
      return (
        <DurationInput
          label="Wait For"
          disabled={readOnly}
          value={step.seconds === 0 ? null : step.seconds}
          onChange={(seconds) => {
            onChange({ ...step, seconds: seconds ?? 0 });
          }}
        />
      );
    case "end_task":
      return (
        <>
          <Stack gap={4}>
            <Text size="sm" fw={500}>
              End As
            </Text>
            <SegmentedControl
              aria-label="End as"
              w="fit-content"
              disabled={readOnly}
              data={[
                { value: "succeeded", label: "Succeeded" },
                { value: "failed", label: "Failed" },
              ]}
              value={step.succeeded ? "succeeded" : "failed"}
              onChange={(v) => {
                onChange({ ...step, succeeded: v === "succeeded" });
              }}
            />
          </Stack>
          <ValueInput
            label="Message"
            variables={variables}
            readOnly={readOnly}
            value={step.message}
            onValueChange={(message) => {
              onChange({ ...step, message });
            }}
          />
        </>
      );
    case "if":
      return (
        <>
          <ConditionFields
            condition={step.condition}
            variables={variables}
            readOnly={readOnly}
            onChange={(condition) => {
              onChange({ ...step, condition });
            }}
          />
          <Switch
            label="Else"
            description={
              step.otherwise !== null && step.otherwise.length > 0
                ? "Holds rows. Move or delete them to turn it off."
                : "Other rows to run when the condition does not hold."
            }
            disabled={readOnly || (step.otherwise !== null && step.otherwise.length > 0)}
            checked={step.otherwise !== null}
            onChange={(e) => {
              onChange({ ...step, otherwise: e.currentTarget.checked ? [] : null });
            }}
          />
        </>
      );
    case "loop": {
      const { repeat } = step;
      return (
        <>
          <SegmentedControl
            aria-label="Repeat"
            w="fit-content"
            disabled={readOnly}
            data={[
              { value: "times", label: "A number of times" },
              { value: "while", label: "While a condition holds" },
            ]}
            value={repeat.kind}
            onChange={(kind) => {
              if (kind === repeat.kind) return;
              onChange({
                ...step,
                repeat:
                  kind === "times"
                    ? { kind, times: 3 }
                    : {
                        kind,
                        condition: {
                          join: "all",
                          tests: [{ variable: "exit_code", comparison: "not_equals", value: "0" }],
                        },
                      },
              });
            }}
          />
          {repeat.kind === "times" ? (
            <NumberInput
              label="Times"
              maw="10rem"
              min={1}
              max={1000}
              allowDecimal={false}
              allowNegative={false}
              clampBehavior="none"
              readOnly={readOnly}
              value={repeat.times === 0 ? "" : repeat.times}
              onChange={(v) => {
                onChange({
                  ...step,
                  repeat: { kind: "times", times: typeof v === "number" ? v : 0 },
                });
              }}
            />
          ) : (
            <>
              <ConditionFields
                condition={repeat.condition}
                variables={variables}
                readOnly={readOnly}
                onChange={(condition) => {
                  onChange({ ...step, repeat: { kind: "while", condition } });
                }}
              />
              <Text size="sm" c="dimmed">
                Looked at before every round. After 1,000 rounds the run fails.
              </Text>
            </>
          )}
        </>
      );
    }
  }
}

function RunFields({
  step,
  onChange,
  variables,
  readOnly,
}: {
  step: Extract<Step, { kind: "run" }>;
  onChange: (step: Step) => void;
  variables: Variables;
  readOnly: boolean;
}) {
  const editor = useRef<CodeEditorHandle>(null);
  return (
    <>
      <CodeEditor
        ref={editor}
        label="Script"
        lines={14}
        readOnly={readOnly}
        value={step.script}
        onChange={(script) => {
          onChange({ ...step, script });
        }}
      />
      <Group gap="sm" align="flex-start" wrap="nowrap">
        <Text size="sm" c="dimmed" style={{ flex: 1 }}>
          {step.shell === "bash" ? "Skipped on Windows. " : "Skipped except on Windows. "}
          Variables reach the script as environment variables, such as{" "}
          <Code>{READS[step.shell]("device_name")}</Code>. A line it prints as{" "}
          <Code>::outpost set name=value</Code> sets a variable for the rows after it, and is left
          out of the output: <Code>{SETS[step.shell]}</Code>
        </Text>
        {!readOnly && (
          <VariableMenu
            variables={variables}
            label="Insert Variable"
            onPick={(name) => {
              editor.current?.insert(READS[step.shell](name));
            }}
          />
        )}
      </Group>
      <Group gap="lg" align="flex-start">
        <DurationInput
          label="Timeout"
          description="Optional, for this row alone."
          disabled={readOnly}
          value={step.timeout}
          onChange={(timeout) => {
            onChange({ ...step, timeout });
          }}
        />
        <NumberInput
          label="Retries"
          description="If it fails, up to 5."
          min={0}
          max={5}
          allowDecimal={false}
          w="10rem"
          readOnly={readOnly}
          value={step.retries}
          onChange={(v) => {
            onChange({ ...step, retries: typeof v === "number" ? v : 0 });
          }}
        />
        <TextInput
          label="Save Output To"
          description="A variable. Optional."
          w="14rem"
          readOnly={readOnly}
          value={step.save_output_to ?? ""}
          onChange={(e) => {
            const name = e.currentTarget.value.trim();
            onChange({ ...step, save_output_to: name === "" ? null : name });
          }}
        />
      </Group>
    </>
  );
}
