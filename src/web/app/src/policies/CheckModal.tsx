// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  Button,
  Group,
  Modal,
  NumberInput,
  Select,
  Stack,
  Switch,
  TagsInput,
  Text,
  TextInput,
} from "@mantine/core";
import { useForm } from "@mantine/form";
import type { CheckView } from "./queries";
import { CHECK_KINDS, kindLabel, newId, type CheckKind } from "./words";

/** Every field of every kind; only those of the chosen kind are used. */
interface Values {
  kind: CheckKind;
  name: string;
  severity: CheckView["severity"];
  enabled: boolean;
  percent: number | string;
  minutes: number | string;
  days: number | string;
  free: number | string;
  unit: "percent" | "gigabytes";
  volumes: "all" | "system" | "named";
  names: string[];
  windows: string;
  linux: string;
  devices: "all" | "desktops" | "servers";
}

const NEW: Values = {
  kind: "cpu",
  name: "",
  severity: "warning",
  enabled: true,
  percent: 90,
  minutes: 15,
  days: 7,
  free: 10,
  unit: "percent",
  volumes: "all",
  names: [],
  windows: "",
  linux: "",
  devices: "servers",
};

function valuesOf(c: CheckView): Values {
  const common = {
    ...NEW,
    kind: c.kind,
    name: c.name,
    severity: c.severity,
    enabled: c.enabled,
  };
  switch (c.kind) {
    case "cpu":
    case "memory":
      return { ...common, percent: c.percent, minutes: c.minutes };
    case "disk":
      return {
        ...common,
        free: c.free,
        unit: c.unit,
        volumes: c.volumes,
        names: c.names ?? [],
      };
    case "service":
      return { ...common, windows: c.windows ?? "", linux: c.linux ?? "" };
    case "offline":
      return { ...common, minutes: c.minutes, devices: c.devices };
    case "updates_missing":
    case "restart_pending":
      return { ...common, days: c.days };
  }
}

function checkOf(v: Values, id: string): CheckView {
  const common = {
    id,
    name: v.name.trim(),
    severity: v.severity,
    enabled: v.enabled,
  };
  const name = (s: string) => (s.trim() === "" ? null : s.trim());
  switch (v.kind) {
    case "cpu":
    case "memory":
      return {
        ...common,
        kind: v.kind,
        percent: Number(v.percent),
        minutes: Number(v.minutes),
      };
    case "disk":
      return {
        ...common,
        kind: v.kind,
        free: Number(v.free),
        unit: v.unit,
        volumes: v.volumes,
        names: v.volumes === "named" ? v.names : [],
      };
    case "service":
      return {
        ...common,
        kind: v.kind,
        windows: name(v.windows),
        linux: name(v.linux),
      };
    case "offline":
      return {
        ...common,
        kind: v.kind,
        minutes: Number(v.minutes),
        devices: v.devices,
      };
    case "updates_missing":
    case "restart_pending":
      return { ...common, kind: v.kind, days: Number(v.days) };
  }
}

function within(value: number | string, min: number, max: number): string | null {
  const n = Number(value);
  return value !== "" && Number.isInteger(n) && n >= min && n <= max
    ? null
    : `Enter a number from ${String(min)} to ${String(max)}.`;
}

/** The limits are the server's (core/model policy.rs). */
function validate(v: Values) {
  const errors: Partial<Record<keyof Values, string | null>> = {};
  if (v.name.trim() === "") errors.name = "Enter a name.";
  switch (v.kind) {
    case "cpu":
    case "memory":
      errors.percent = within(v.percent, 1, 99);
      errors.minutes = within(v.minutes, 1, 1440);
      break;
    case "disk":
      errors.free = v.unit === "percent" ? within(v.free, 1, 99) : within(v.free, 1, 1_000_000);
      if (v.volumes === "named" && v.names.length === 0) errors.names = "Name at least one volume.";
      break;
    case "service":
      if (v.windows.trim() === "" && v.linux.trim() === "") {
        errors.windows = "Enter a name for at least one system.";
      }
      break;
    case "offline":
      errors.minutes = within(v.minutes, 1, 10_080);
      break;
    case "updates_missing":
    case "restart_pending":
      errors.days = within(v.days, 1, 365);
      break;
  }
  return errors;
}

/** Edits a check, or makes a new one with `"new"`; closed while null. */
export function CheckModal({
  check,
  onClose,
  onDone,
}: {
  check: CheckView | "new" | null;
  onClose: () => void;
  onDone: (check: CheckView) => void;
}) {
  return (
    <Modal
      opened={check !== null}
      onClose={onClose}
      title={check === "new" ? "Add Check" : "Edit Check"}
      centered
    >
      {check !== null && (
        <CheckForm check={check === "new" ? null : check} onClose={onClose} onDone={onDone} />
      )}
    </Modal>
  );
}

function CheckForm({
  check,
  onClose,
  onDone,
}: {
  check: CheckView | null;
  onClose: () => void;
  onDone: (check: CheckView) => void;
}) {
  const form = useForm<Values>({
    mode: "controlled",
    initialValues: check === null ? NEW : valuesOf(check),
    validate,
  });
  const v = form.getValues();
  const field = (name: keyof Values) => ({
    key: form.key(name),
    ...form.getInputProps(name),
  });
  const number = (name: keyof Values, label: string, suffix?: string) => {
    const { key, ...props } = field(name);
    return (
      <NumberInput
        key={key}
        label={label}
        suffix={suffix}
        min={1}
        allowDecimal={false}
        allowNegative={false}
        clampBehavior="none"
        style={{ flex: 1 }}
        {...props}
      />
    );
  };
  const text = (name: "name" | "windows" | "linux", label: string, more: object = {}) => {
    const { key, ...props } = field(name);
    return <TextInput key={key} label={label} {...more} {...props} />;
  };
  const choice = (name: keyof Values, label: string, data: { value: string; label: string }[]) => {
    const { key, ...props } = field(name);
    return (
      <Select
        key={key}
        label={label}
        data={data}
        allowDeselect={false}
        style={{ flex: 1 }}
        {...props}
      />
    );
  };

  return (
    <form
      // Within the policy's own form, which this must not submit.
      onSubmit={(e) => {
        e.stopPropagation();
        form.onSubmit((values) => {
          onDone(checkOf(values, check?.id ?? newId()));
        })(e);
      }}
      noValidate
    >
      <Stack gap="md">
        {check === null ? (
          choice("kind", "Check", [...CHECK_KINDS])
        ) : (
          <Text size="sm" c="dimmed">
            {kindLabel(check.kind)}
          </Text>
        )}
        {text("name", "Name", {
          description: "What its alerts are called.",
          maxLength: 100,
          "data-autofocus": true,
        })}
        {(v.kind === "cpu" || v.kind === "memory") && (
          <Group gap="sm" align="flex-start" wrap="nowrap">
            {number("percent", "Above", "%")}
            {number("minutes", "For Minutes")}
          </Group>
        )}
        {v.kind === "disk" && (
          <>
            <Group gap="sm" align="flex-start" wrap="nowrap">
              {number("free", "Free Space Under")}
              {choice("unit", "Unit", [
                { value: "percent", label: "Percent" },
                { value: "gigabytes", label: "GB" },
              ])}
            </Group>
            {choice("volumes", "Volumes", [
              { value: "all", label: "All" },
              { value: "system", label: "The system volume" },
              { value: "named", label: "By name" },
            ])}
            {v.volumes === "named" && (
              <TagsInput
                label="Volume Names"
                description="Drive letters or mount points, such as D: or /srv. Press Enter after each."
                maxTags={20}
                acceptValueOnBlur
                key={form.key("names")}
                {...form.getInputProps("names")}
              />
            )}
          </>
        )}
        {v.kind === "service" && (
          <>
            {text("windows", "Windows Service", {
              description: "Its service name, such as Spooler. Empty: not checked on Windows.",
            })}
            {text("linux", "Linux Unit", {
              description: "Its systemd unit, such as nginx.service. Empty: not checked on Linux.",
            })}
          </>
        )}
        {v.kind === "offline" && (
          <Group gap="sm" align="flex-start" wrap="nowrap">
            {number("minutes", "Not Connected For Minutes")}
            {choice("devices", "Devices", [
              { value: "all", label: "All" },
              { value: "desktops", label: "Desktops" },
              { value: "servers", label: "Servers" },
            ])}
          </Group>
        )}
        {v.kind === "updates_missing" && number("days", "Missing For Days")}
        {v.kind === "restart_pending" && number("days", "Pending For Days")}
        {choice("severity", "Severity", [
          { value: "warning", label: "Warning" },
          { value: "critical", label: "Critical" },
        ])}
        <Switch
          label="On"
          key={form.key("enabled")}
          {...form.getInputProps("enabled", { type: "checkbox" })}
        />
        <Group justify="flex-end" gap="sm">
          <Button variant="default" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit">{check === null ? "Add" : "Done"}</Button>
        </Group>
      </Stack>
    </form>
  );
}
