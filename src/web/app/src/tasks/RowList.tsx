// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import {
  ActionIcon,
  Badge,
  Button,
  Group,
  Menu,
  Switch,
  Text,
  Tooltip,
  VisuallyHidden,
} from "@mantine/core";
import {
  IconArrowsSplit2,
  IconBrandPowershell,
  IconClockPause,
  IconCopy,
  IconFlag,
  IconGitBranch,
  IconGripVertical,
  IconMessage,
  IconPencil,
  IconPlus,
  IconRepeat,
  IconTerminal,
  IconTrash,
  IconVariable,
} from "@tabler/icons-react";
import { useRef, useState, type DragEvent } from "react";
import classes from "./RowList.module.css";
import { RowModal } from "./RowModal";
import {
  branches,
  duplicate,
  insert,
  isInside,
  move,
  newRow,
  nudge,
  numbers,
  remove,
  samePlace,
  TOP,
  update,
  type NewRow,
  type Place,
  type Row,
} from "./rows";
import type { Variables } from "./variables";
import { VariableText } from "./VariableText";
import { rowTitle } from "./words";

type Entry = [NewRow, string, typeof IconRepeat];

const LOGIC: Entry[] = [
  ["if", "If/Then", IconGitBranch],
  ["if_else", "If/Then/Else", IconArrowsSplit2],
  ["loop", "Loop", IconRepeat],
];
const ACTIONS: Entry[] = [
  ["run_powershell", "Run PowerShell", IconBrandPowershell],
  ["run_batch", "Run Batch", IconTerminal],
  ["run_bash", "Run Bash", IconTerminal],
  ["set_variable", "Set Variable", IconVariable],
  ["log", "Log", IconMessage],
  ["wait", "Wait", IconClockPause],
  ["end_task", "End Task", IconFlag],
];

interface Drop {
  place: Place;
  index: number;
  /** The row whose line shows where, and on which side; null: the list's end. */
  at: string | null;
  side: "before" | "after";
}

interface Shared {
  rows: readonly Row[];
  onChange: (rows: Row[]) => void;
  readOnly: boolean;
  problems: ReadonlyMap<string, readonly string[]>;
  numbers: ReadonlyMap<string, number>;
  edit: (row: Row) => void;
  add: (kind: NewRow, place: Place, index: number) => void;
  dragged: string | null;
  setDragged: (id: string | null) => void;
  drop: Drop | null;
  setDrop: (drop: Drop | null) => void;
  finish: () => void;
}

interface Props {
  rows: readonly Row[];
  onChange: (rows: Row[]) => void;
  variables: Variables;
  readOnly: boolean;
  /** What the server had against rows, by their ids. */
  problems: ReadonlyMap<string, readonly string[]>;
}

/**
 * The rows of a Script Editor task. A row's handle drags it anywhere, into
 * and out of logic rows; with the keyboard, the arrow keys on it do.
 */
export function RowList({ rows, onChange, variables, readOnly, problems }: Props) {
  const [dragged, setDragged] = useState<string | null>(null);
  const [drop, setDrop] = useState<Drop | null>(null);
  const [editing, setEditing] = useState<{
    row: Row;
    /** Where a new one goes; null for one that is there. */
    to: { place: Place; index: number } | null;
  } | null>(null);

  const shared: Shared = {
    rows,
    onChange,
    readOnly,
    problems,
    numbers: numbers(rows),
    edit: (row) => {
      setEditing({ row, to: null });
    },
    add: (kind, place, index) => {
      setEditing({ row: newRow(kind), to: { place, index } });
    },
    dragged,
    setDragged,
    drop,
    setDrop,
    finish: () => {
      if (dragged !== null && drop !== null) {
        const next = move(rows, dragged, drop.place, drop.index);
        if (next !== null) onChange(next);
      }
      setDragged(null);
      setDrop(null);
    },
  };
  const id = editing?.row.id;
  return (
    <>
      <div data-rows>
        <RowGroup shared={shared} place={TOP} rows={rows} label="Rows" />
      </div>
      <RowModal
        row={editing?.row ?? null}
        adding={editing !== null && editing.to !== null}
        problems={(id === undefined ? undefined : problems.get(id)) ?? []}
        variables={variables}
        readOnly={readOnly}
        onClose={() => {
          setEditing(null);
        }}
        onDone={(row) => {
          if (editing !== null) {
            onChange(
              editing.to === null
                ? update(rows, row.id, () => row)
                : insert(rows, editing.to.place, editing.to.index, row),
            );
          }
          setEditing(null);
        }}
      />
    </>
  );
}

function RowGroup({
  shared,
  place,
  rows,
  label,
}: {
  shared: Shared;
  place: Place;
  rows: readonly Row[];
  label: string;
}) {
  const { drop, dragged } = shared;
  const last = drop?.at === null && samePlace(drop.place, place);
  const over = (event: DragEvent) => {
    if (dragged === null || isInside(shared.rows, dragged, place)) return;
    event.preventDefault();
    event.stopPropagation();
    shared.setDrop({ place, index: rows.length, at: null, side: "after" });
  };
  return (
    <>
      <ol className={classes.group} aria-label={label}>
        {rows.map((row, index) => (
          <RowItem key={row.id} shared={shared} place={place} index={index} row={row} />
        ))}
      </ol>
      <div
        className={classes.end}
        data-drop={last || undefined}
        onDragOver={over}
        onDrop={(event) => {
          event.preventDefault();
          shared.finish();
        }}
      >
        {rows.length === 0 && (
          <Text size="sm" c="dimmed" pb={4}>
            No rows yet.
          </Text>
        )}
        {!shared.readOnly && (
          <AddRow
            label={place.row === null ? "Add Row" : `Add Row to ${label}`}
            onAdd={(kind) => {
              shared.add(kind, place, rows.length);
            }}
          />
        )}
      </div>
    </>
  );
}

function AddRow({ label, onAdd }: { label: string; onAdd: (kind: NewRow) => void }) {
  const items = (entries: Entry[]) =>
    entries.map(([kind, name, Icon]) => (
      <Menu.Item
        key={kind}
        leftSection={<Icon aria-hidden size="1rem" stroke={1.75} />}
        onClick={() => {
          onAdd(kind);
        }}
      >
        {name}
      </Menu.Item>
    ));
  return (
    <Menu position="bottom-start">
      <Menu.Target>
        <Button
          variant="default"
          size="xs"
          aria-label={label}
          leftSection={<IconPlus aria-hidden size="1rem" />}
        >
          Add Row
        </Button>
      </Menu.Target>
      <Menu.Dropdown>
        <Menu.Label>Logic</Menu.Label>
        {items(LOGIC)}
        <Menu.Label>Actions</Menu.Label>
        {items(ACTIONS)}
      </Menu.Dropdown>
    </Menu>
  );
}

function RowItem({
  shared,
  place,
  index,
  row,
}: {
  shared: Shared;
  place: Place;
  index: number;
  row: Row;
}) {
  const line = useRef<HTMLDivElement>(null);
  const { rows, onChange, readOnly, dragged, drop } = shared;
  const n = String(shared.numbers.get(row.id) ?? "");
  const problems = shared.problems.get(row.id) ?? [];
  const inner = branches(row);
  const first = inner[0];

  const over = (event: DragEvent) => {
    if (dragged === null || line.current === null || isInside(rows, dragged, place)) return;
    event.preventDefault();
    event.stopPropagation();
    const box = line.current.getBoundingClientRect();
    const before = event.clientY < box.top + box.height / 2;
    // Under a logic row's own line is the first place inside it.
    if (!before && first !== undefined && !isInside(rows, dragged, first.place)) {
      shared.setDrop({ place: first.place, index: 0, at: row.id, side: "after" });
    } else {
      shared.setDrop({
        place,
        index: before ? index : index + 1,
        at: row.id,
        side: before ? "before" : "after",
      });
    }
  };

  return (
    <li>
      <div
        ref={line}
        className={classes.line}
        data-error={problems.length > 0 || undefined}
        data-dragged={dragged === row.id || undefined}
        data-drop={drop?.at === row.id ? drop.side : undefined}
        onDragOver={over}
        onDrop={(event) => {
          event.preventDefault();
          shared.finish();
        }}
      >
        {!readOnly && (
          <Tooltip label="Drag to move, or use the arrow keys" openDelay={600}>
            <ActionIcon
              variant="subtle"
              color="gray"
              size="sm"
              className={classes.handle}
              aria-label={`Move row ${n}`}
              draggable
              onDragStart={(event) => {
                event.dataTransfer.effectAllowed = "move";
                event.dataTransfer.setData("text/plain", rowTitle(row));
                if (line.current !== null) event.dataTransfer.setDragImage(line.current, 12, 12);
                shared.setDragged(row.id);
              }}
              onDragEnd={() => {
                shared.setDragged(null);
                shared.setDrop(null);
              }}
              onKeyDown={(event) => {
                const by = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : null;
                if (by === null) return;
                event.preventDefault();
                const next = nudge(rows, row.id, by);
                if (next === null) return;
                onChange(next);
                // Put elsewhere it is drawn anew: the focus goes along.
                const list = event.currentTarget.closest("[data-rows]");
                window.requestAnimationFrame(() => {
                  list?.querySelector<HTMLElement>(`[data-handle="${row.id}"]`)?.focus();
                });
              }}
              data-handle={row.id}
            >
              <IconGripVertical aria-hidden size="1rem" stroke={1.75} />
            </ActionIcon>
          </Tooltip>
        )}
        <Text size="sm" c="dimmed" className={classes.number}>
          {n}
        </Text>
        <Text
          size="sm"
          component="div"
          className={classes.words}
          data-off={!row.enabled || undefined}
          title={rowTitle(row)}
        >
          <VariableText>{rowTitle(row)}</VariableText>
          {!row.enabled && <VisuallyHidden> (off)</VisuallyHidden>}
        </Text>
        {row.on_failure === "continue" && (
          <Badge variant="light" color="gray" size="sm" style={{ flex: "none" }}>
            Continues on failure
          </Badge>
        )}
        <Switch
          size="xs"
          aria-label={`Row ${n} enabled`}
          disabled={readOnly}
          checked={row.enabled}
          onChange={(e) => {
            const enabled = e.currentTarget.checked;
            onChange(update(rows, row.id, (r) => ({ ...r, enabled })));
          }}
        />
        <Group gap={2} wrap="nowrap">
          <ActionIcon
            variant="subtle"
            color="gray"
            aria-label={`${readOnly ? "Show" : "Edit"} row ${n}`}
            onClick={() => {
              shared.edit(row);
            }}
          >
            <IconPencil aria-hidden size="1rem" stroke={1.75} />
          </ActionIcon>
          {!readOnly && (
            <>
              <ActionIcon
                variant="subtle"
                color="gray"
                aria-label={`Duplicate row ${n}`}
                onClick={() => {
                  onChange(duplicate(rows, row.id));
                }}
              >
                <IconCopy aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
              <ActionIcon
                variant="subtle"
                color="red"
                aria-label={`Delete row ${n}`}
                onClick={() => {
                  onChange(remove(rows, row.id));
                }}
              >
                <IconTrash aria-hidden size="1rem" stroke={1.75} />
              </ActionIcon>
            </>
          )}
        </Group>
      </div>
      {problems.map((p) => (
        <Text key={p} size="sm" c="var(--mantine-color-error)" pl="xs">
          {p}
        </Text>
      ))}
      {inner.map((b) => {
        const name =
          b.place.branch === "otherwise" ? "Else" : b.place.branch === "then" ? "Then" : "Loop";
        return (
          <div key={b.place.branch}>
            {inner.length > 1 && (
              <Text size="sm" fw={500} mt={4} ml="xs">
                {name}
              </Text>
            )}
            <div className={classes.inner}>
              <RowGroup
                shared={shared}
                place={b.place}
                rows={b.rows}
                label={`${name} of row ${n}`}
              />
            </div>
          </div>
        );
      })}
    </li>
  );
}
