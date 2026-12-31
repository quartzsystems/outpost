// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Box, Stack, Text } from "@mantine/core";
import { PackageLink } from "../packages/PackagePicker";
import { PolicyLink } from "../policies/PolicyLink";
import { Facts, type FactRow } from "./Facts";
import type { DeviceView } from "./queries";

/** What decides how the device is treated. */
export function DeviceSettings({ device }: { device: DeviceView }) {
  return (
    <Box maw="40rem">
      <Facts title="Package and Policies" rows={policyRows(device)} />
    </Box>
  );
}

/** Which version of the policy an agent runs, against the current one. */
function runs(version: number | null, current: number): string {
  if (version === null) return "Not reported yet";
  return version === current ? "Up to date" : "An older version; it updates when connected";
}

function policyRows(device: DeviceView): FactRow[] {
  const { policy } = device;
  return [
    ["Package", <PackageLink key="package" of={policy.package} />],
    ["Assigned", policy.package_is_default ? "As the default" : `To the site ${device.site.name}`],
    ["Endpoint policy", <PolicyLink key="endpoint" policy={policy} />],
    [
      "Update policy",
      policy.updates === null ? "None" : <PolicyLink key="updates" policy={policy.updates} />,
    ],
    [
      "Communicator policy",
      policy.communicator === null ? (
        "None"
      ) : (
        <Stack key="communicator" gap={0}>
          <PolicyLink policy={policy.communicator} />
          {policy.tray_problem !== "" && (
            <Text size="xs" c="dimmed">
              No tray icon: {policy.tray_problem}
            </Text>
          )}
        </Stack>
      ),
    ],
    ["Version", String(policy.version)],
    ["Agent runs", runs(policy.rmm_version, policy.version)],
    ["Remote agent runs", runs(policy.remote_version, policy.version)],
    [
      "Remote access",
      policy.remote_access === null ? "Not reported yet" : policy.remote_access ? "On" : "Off",
    ],
  ];
}
