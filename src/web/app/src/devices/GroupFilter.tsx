// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { ActionIcon, Indicator, Popover, Select } from "@mantine/core";
import { IconFilter } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { groupsQueryOptions } from "../groups/queries";

/** The filter button of the Devices page, and its panel. */
export function GroupFilter({
  companyId,
  value,
  onChange,
}: {
  /** Leaves out groups that can hold none of this company's devices. */
  companyId?: string;
  value: string | undefined;
  onChange: (group: string | undefined) => void;
}) {
  const groups = useQuery(groupsQueryOptions);
  return (
    <Popover position="bottom-start" withArrow trapFocus>
      <Popover.Target>
        <Indicator disabled={value === undefined} size="0.6rem" offset={3}>
          <ActionIcon
            variant="default"
            size="input-sm"
            aria-label={value === undefined ? "Filters" : "Filters: 1 set"}
          >
            <IconFilter aria-hidden size="1rem" stroke={1.75} />
          </ActionIcon>
        </Indicator>
      </Popover.Target>
      <Popover.Dropdown>
        <Select
          label="Group"
          placeholder="All devices"
          w="16rem"
          searchable
          clearable
          nothingFoundMessage="No groups found"
          comboboxProps={{ withinPortal: false }}
          data={(groups.data ?? [])
            .filter(
              (g) =>
                companyId === undefined || g.company_id === null || g.company_id === companyId,
            )
            .map((g) => ({ value: g.id, label: g.name }))}
          value={value ?? null}
          onChange={(group) => {
            onChange(group ?? undefined);
          }}
        />
      </Popover.Dropdown>
    </Popover>
  );
}
