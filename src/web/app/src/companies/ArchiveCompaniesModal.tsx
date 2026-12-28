// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, Group, Modal, Stack, Text } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useArchiveCompanies, type CompanyView } from "./queries";

interface Props {
  /** The companies to archive; empty or null when closed. */
  companies: readonly CompanyView[] | null;
  onClose: () => void;
  onArchived: () => void;
}

/** Confirms archiving one company or several. */
export function ArchiveCompaniesModal({ companies, onClose, onArchived }: Props) {
  const archive = useArchiveCompanies();
  const list = companies ?? [];
  const one = list.length === 1 ? list[0] : undefined;
  const title = one === undefined ? `Archive ${String(list.length)} Companies` : "Archive Company";
  const close = () => {
    archive.reset();
    onClose();
  };

  return (
    <Modal opened={list.length > 0} onClose={close} title={title} centered>
      <Stack gap="md">
        {archive.error !== null && (
          <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />}>
            {archive.error.message}
          </Alert>
        )}
        <Text size="sm">
          {one === undefined ? (
            <>Archive these {list.length} companies?</>
          ) : (
            <>
              Archive <b>{one.name}</b>?
            </>
          )}{" "}
          Archived companies leave every list and can no longer be changed. Nothing in them is
          deleted.
        </Text>
        <Group justify="flex-end">
          <Button variant="default" onClick={close}>
            Cancel
          </Button>
          <Button
            color="red.8"
            loading={archive.isPending}
            onClick={() => {
              archive.mutate(
                list.map((o) => o.id),
                {
                  onSuccess: () => {
                    archive.reset();
                    onArchived();
                  },
                },
              );
            }}
          >
            {title}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
