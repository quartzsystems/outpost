// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Center, Group, Loader, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useQuery } from "@tanstack/react-query";
import { DataTable, type Column } from "../components/DataTable";
import {
  enrollmentTokensQueryOptions,
  useRevokeEnrollmentToken,
  type EnrollmentTokenView,
} from "./queries";
import { dateTime } from "./words";

/** The enrollment tokens still in force, which can be revoked. */
export function EnrollmentTokens() {
  const tokens = useQuery(enrollmentTokensQueryOptions);
  const revoke = useRevokeEnrollmentToken();

  const columns: Column<EnrollmentTokenView>[] = [
    { key: "company", header: "Company", sortValue: (t) => t.company_name, render: (t) => t.company_name },
    { key: "site", header: "Site", sortValue: (t) => t.site.name, render: (t) => t.site.name },
    {
      key: "expires",
      header: "Expires",
      sortValue: (t) => new Date(t.expires_at).getTime(),
      render: (t) => dateTime(t.expires_at),
    },
    {
      key: "uses",
      header: "Uses",
      sortValue: (t) => t.uses,
      render: (t) =>
        t.max_uses === null ? String(t.uses) : `${String(t.uses)} of ${String(t.max_uses)}`,
    },
    {
      key: "actions",
      header: "Actions",
      align: "right",
      width: "7rem",
      render: (t) => (
        <Group justify="flex-end">
          <Button
            variant="subtle"
            color="red"
            size="compact-sm"
            aria-label={`Revoke the token for ${t.site.name}, ${t.company_name}`}
            loading={revoke.isPending && revoke.variables === t.id}
            onClick={() => {
              revoke.mutate(t.id);
            }}
          >
            Revoke
          </Button>
        </Group>
      ),
    },
  ];

  const error = tokens.error ?? revoke.error;
  return (
    <Stack gap="md">
      <Text size="sm" c="dimmed">
        An installer enrolls devices with the token it carries. Revoking a token stops that; devices
        already enrolled stay.
      </Text>
      {error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
          {error.message}
        </Alert>
      )}
      {tokens.isPending && (
        <Center py="md">
          <Loader size="sm" aria-label="Loading tokens" />
        </Center>
      )}
      {tokens.data?.length === 0 && (
        <Text size="sm" c="dimmed">
          No enrollment tokens.
        </Text>
      )}
      {tokens.data !== undefined && tokens.data.length > 0 && (
        <DataTable
          id="enrollment-tokens"
          label="Enrollment tokens"
          columns={columns}
          rows={tokens.data}
          rowKey={(t) => t.id}
          defaultSort={{ key: "expires", direction: "asc" }}
          minWidth="36rem"
        />
      )}
    </Stack>
  );
}
