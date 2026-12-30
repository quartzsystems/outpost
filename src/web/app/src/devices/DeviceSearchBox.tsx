// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Combobox, Group, Loader, ScrollArea, Text, TextInput, useCombobox } from "@mantine/core";
import { useDebouncedValue } from "@mantine/hooks";
import { IconSearch } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import type { DeviceSearch } from "./deviceSearch";
import {
  FIELD_LABEL,
  filterOf,
  SHORTEST,
  suggestionsQueryOptions,
  type DeviceSearchField,
  type DeviceSuggestion,
  type SearchScope,
} from "./search";

/** A text with the first place where it has `part` in bold. */
function Matched({ text, part }: { text: string; part: string }) {
  const at = text.toLowerCase().indexOf(part.toLowerCase());
  if (at === -1) return text;
  return (
    <>
      {text.slice(0, at)}
      <Text span inherit fw={700}>
        {text.slice(at, at + part.length)}
      </Text>
      {text.slice(at + part.length)}
    </>
  );
}

const amount = (n: number) => (n === 1 ? "1 device" : `${String(n)} devices`);

function Suggestion({ s, part }: { s: DeviceSuggestion; part: string }) {
  return (
    <Group justify="space-between" gap="md" wrap="nowrap">
      <Text size="sm" truncate>
        <Matched text={s.text.trim()} part={part} />
        {s.of !== null && s.of !== s.text && (
          <Text span size="sm" c="dimmed">
            {" · "}
            <Matched text={s.of} part={part} />
          </Text>
        )}
      </Text>
      {s.devices !== null && (
        <Text size="xs" c="dimmed" style={{ whiteSpace: "nowrap" }}>
          {amount(s.devices)}
        </Text>
      )}
    </Group>
  );
}

/**
 * The search box of a list of devices. While someone types it suggests what
 * they could mean; choosing that, or Enter, filters the list or opens a
 * device.
 */
export function DeviceSearchBox({
  scope,
  onFilter,
}: {
  scope: SearchScope;
  /** Adds a filter; `name` is what people call the company or site in it. */
  onFilter: (filter: DeviceSearch, name?: string) => void;
}) {
  const navigate = useNavigate();
  const [text, setText] = useState("");
  const typed = text.trim();
  const [q] = useDebouncedValue(typed, 200);
  const box = useCombobox({
    onDropdownClose: () => {
      box.resetSelectedOption();
    },
  });
  const { data, isFetching } = useQuery(suggestionsQueryOptions(q, scope));
  const groups = typed.length >= SHORTEST && q.length >= SHORTEST ? (data ?? []) : [];

  const done = () => {
    setText("");
    box.closeDropdown();
  };
  const choose = (value: string) => {
    const [field, n] = value.split(":") as [DeviceSearchField, string];
    if (n === "all") {
      onFilter({ in: field, found: q });
      done();
      return;
    }
    const s = groups.find((g) => g.field === field)?.items[Number(n)];
    if (s === undefined) return;
    const filter = filterOf(field, s);
    done();
    if (filter !== null) onFilter(filter, s.text);
    else {
      void navigate({
        to: "/devices/$shortId",
        params: { shortId: String(s.device_short_id) },
      });
    }
  };

  return (
    <Combobox store={box} onOptionSubmit={choose} position="bottom-start" width="26rem">
      <Combobox.Target>
        <TextInput
          aria-label="Search devices"
          placeholder="Search devices"
          leftSection={<IconSearch aria-hidden size="1rem" stroke={1.75} />}
          rightSection={isFetching ? <Loader size="xs" aria-hidden /> : null}
          value={text}
          onChange={(e) => {
            setText(e.currentTarget.value);
            box.resetSelectedOption();
            box.openDropdown();
          }}
          onFocus={() => {
            box.openDropdown();
          }}
          onBlur={() => {
            box.closeDropdown();
          }}
          onKeyDown={(e) => {
            // With a suggestion chosen, the box itself takes Enter.
            if (e.key !== "Enter" || typed === "") return;
            if (box.dropdownOpened && box.getSelectedOptionIndex() !== -1) return;
            onFilter({ q: typed });
            done();
          }}
          w="16rem"
          style={{ flex: "none" }}
        />
      </Combobox.Target>
      <Combobox.Dropdown hidden={groups.length === 0}>
        <Combobox.Options aria-label="Suggestions">
          <ScrollArea.Autosize mah="28rem" type="scroll">
            {groups.map((g) => (
              <Combobox.Group key={g.field} label={FIELD_LABEL[g.field]}>
                {g.items.map((s, i) => (
                  <Combobox.Option key={`${s.id ?? ""}${s.text}${String(i)}`} value={`${g.field}:${String(i)}`}>
                    <Suggestion s={s} part={q} />
                  </Combobox.Option>
                ))}
                {g.total > g.items.length && (
                  <Combobox.Option value={`${g.field}:all`}>
                    <Text size="sm" c="dimmed">
                      View all {g.total} matches
                    </Text>
                  </Combobox.Option>
                )}
              </Combobox.Group>
            ))}
          </ScrollArea.Autosize>
        </Combobox.Options>
      </Combobox.Dropdown>
    </Combobox>
  );
}
