// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { MultiSelect } from "@mantine/core";
import { CLASSIFICATIONS } from "../policies/updateWords";
import { classificationsOf, severitiesOf } from "./search";
import { SEVERITIES } from "./words";

interface Value {
  classification?: string;
  severity?: string;
}

const joined = (v: readonly string[]) => (v.length === 0 ? undefined : v.join(","));

/** Filters updates by what they are. */
export function UpdateFields({
  value,
  onChange,
}: {
  value: Value;
  onChange: (change: Value) => void;
}) {
  const classifications = classificationsOf(value);
  const severities = severitiesOf(value);
  return (
    <>
      <MultiSelect
        label="Classification"
        placeholder={classifications.length === 0 ? "All" : undefined}
        miw="13rem"
        maw="24rem"
        clearable
        data={CLASSIFICATIONS.map(({ value: v, label }) => ({ value: v, label }))}
        value={classifications}
        onChange={(v) => {
          onChange({ classification: joined(v) });
        }}
      />
      <MultiSelect
        label="Severity"
        placeholder={severities.length === 0 ? "All" : undefined}
        miw="10rem"
        maw="20rem"
        clearable
        data={[...SEVERITIES]}
        value={severities}
        onChange={(v) => {
          onChange({ severity: joined(v) });
        }}
      />
    </>
  );
}
