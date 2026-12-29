// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { SegmentedControl, TextInput } from "@mantine/core";
import { RANGES, type Range, type RangeSearch } from "./range";

/** Chooses a time range, or two times of one's own. */
export function RangeFields({
  value,
  usual,
  onChange,
}: {
  value: RangeSearch;
  /** The range when the address names none. */
  usual: Range;
  onChange: (change: RangeSearch) => void;
}) {
  const range = value.range ?? usual;
  const time = (name: "from" | "to", label: string) => (
    <TextInput
      type="datetime-local"
      label={label}
      value={value[name] ?? ""}
      onChange={(e) => {
        const at = e.currentTarget.value;
        onChange({ [name]: at === "" ? undefined : at });
      }}
    />
  );
  return (
    <>
      <SegmentedControl
        aria-label="Time range"
        data={RANGES.map((r) => ({ ...r }))}
        value={range}
        onChange={(next) => {
          onChange({
            range: next === usual ? undefined : next,
            ...(next === "custom" ? {} : { from: undefined, to: undefined }),
          });
        }}
      />
      {range === "custom" && (
        <>
          {time("from", "From")}
          {time("to", "To")}
        </>
      )}
    </>
  );
}
