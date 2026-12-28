// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useEffect } from "react";
import { useDeleteSite, type SiteView } from "./sitesQueries";

/** Asks before deleting `site`; closed while `site` is null. */
export function DeleteSiteModal({
  company,
  site,
  onClose,
}: {
  company: string;
  site: SiteView | null;
  onClose: () => void;
}) {
  const remove = useDeleteSite(company);
  const { reset } = remove;
  useEffect(() => {
    reset();
  }, [site, reset]);

  return (
    <Modal opened={site !== null} onClose={onClose} title="Delete Site" centered>
      {site !== null && (
        <Stack gap="md">
          {remove.isError && (
            <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
              {remove.error.message}
            </Alert>
          )}
          <Text size="sm">
            Delete the site <strong>{site.name}</strong>? Its enrollment tokens stop working.
          </Text>
          <Group justify="flex-end" gap="sm">
            <Button variant="default" onClick={onClose} data-autofocus>
              Cancel
            </Button>
            <Button
              color="red.8"
              loading={remove.isPending}
              onClick={() => {
                remove.mutate(site.id, { onSuccess: onClose });
              }}
            >
              Delete Site
            </Button>
          </Group>
        </Stack>
      )}
    </Modal>
  );
}
