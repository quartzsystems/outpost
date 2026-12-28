// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Button, Group, Modal, Stack, Textarea, TextInput } from "@mantine/core";
import { useState } from "react";
import { useAllCompanies } from "../auth/guards";
import { SaveError } from "../policies/PolicyFields";
import { useSaveGroup, type DeviceGroupDetail } from "./queries";
import { newRules, rulesOf } from "./rules";
import { RulesEditor } from "./RulesEditor";
import { ScopeFields, scopeOf, scopeValue } from "./ScopeFields";

/** A new group of a kind, or the name, description and scope of one. */
export type GroupModalOf = "static" | "dynamic" | DeviceGroupDetail;

export function GroupModal({
  of,
  onClose,
  onSaved,
}: {
  /** Closed while null. */
  of: GroupModalOf | null;
  onClose: () => void;
  onSaved: (group: DeviceGroupDetail) => void;
}) {
  const title =
    of === "static" ? "Add Static Group" : of === "dynamic" ? "Add Dynamic Group" : "Edit Group";
  return (
    <Modal
      opened={of !== null}
      onClose={onClose}
      title={title}
      size={of === "dynamic" ? "80rem" : "md"}
      centered
      closeOnClickOutside={false}
    >
      {of !== null && <Form of={of} onSaved={onSaved} />}
    </Modal>
  );
}

function Form({ of, onSaved }: { of: GroupModalOf; onSaved: (group: DeviceGroupDetail) => void }) {
  const group = typeof of === "string" ? null : of;
  const everywhere = useAllCompanies();
  const save = useSaveGroup();
  const [name, setName] = useState(group?.name ?? "");
  const [description, setDescription] = useState(group?.description ?? "");
  const [scope, setScope] = useState(() =>
    group === null
      ? { kind: everywhere ? ("all" as const) : ("company" as const), company: null, site: null }
      : scopeValue(group.scope),
  );
  const [draft, setDraft] = useState(newRules);
  const [tried, setTried] = useState(false);
  const chosen = scopeOf(scope);
  const rules = of === "dynamic" ? rulesOf(draft) : (group?.rules ?? null);
  const problem =
    chosen === null
      ? "Choose the company or site of the scope."
      : of === "dynamic" && rules === null
        ? "Complete every condition."
        : null;
  return (
    <form
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (name.trim() === "" || chosen === null || problem !== null) return;
        save.mutate(
          { id: group?.id, body: { name, description, scope: chosen, rules } },
          { onSuccess: onSaved },
        );
      }}
    >
      <Stack gap="md">
        <SaveError error={save.error ?? (tried && problem !== null ? new Error(problem) : null)} />
        <Stack gap="sm" maw="28rem">
          <TextInput
            label="Name"
            maxLength={100}
            data-autofocus
            value={name}
            error={tried && name.trim() === "" ? "Enter a name." : null}
            onChange={(e) => {
              setName(e.currentTarget.value);
            }}
          />
          <Textarea
            label="Description"
            autosize
            maxLength={500}
            value={description}
            onChange={(e) => {
              setDescription(e.currentTarget.value);
            }}
          />
          <ScopeFields value={scope} onChange={setScope} />
        </Stack>
        {of === "dynamic" && <RulesEditor value={draft} onChange={setDraft} scope={chosen} />}
        <Group justify="flex-end">
          <Button type="submit" loading={save.isPending}>
            {group === null ? "Create" : "Save"}
          </Button>
        </Group>
      </Stack>
    </form>
  );
}
