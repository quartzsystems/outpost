// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Button, FileButton, Group, Image, Input } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import { useState } from "react";
import markUrl from "../assets/outpost-mark-color.svg";
import { useSetPolicyIcon, type CommunicatorPolicy } from "./queries";

const MAX_BYTES = 256 * 1024;

/** The tray's icon: Outpost's own, or a picture. A change is saved at once. */
export function PolicyIconInput({
  policy,
  canEdit,
}: {
  policy: CommunicatorPolicy;
  canEdit: boolean;
}) {
  const setIcon = useSetPolicyIcon();
  const [problem, setProblem] = useState<string | null>(null);
  const take = (file: File | null) => {
    if (file === null) return;
    if (file.size > MAX_BYTES) {
      setProblem("Choose a picture of at most 256 KB.");
      return;
    }
    setProblem(null);
    setIcon.mutate({ id: policy.id, icon: file });
  };
  const error = problem ?? setIcon.error?.message;
  return (
    <Input.Wrapper
      label="Icon"
      description="Outpost's own, or a PNG or SVG picture of at most 256 KB. It is drawn as a small square; text in an SVG has to be turned into shapes first. A change is saved at once."
    >
      <Group gap="sm" mt="xs">
        <Image
          src={policy.icon_url ?? markUrl}
          alt={policy.icon_url === null ? "Outpost's icon" : "The policy's icon"}
          h="2rem"
          w="2rem"
          fit="contain"
        />
        {canEdit && (
          <FileButton onChange={take} accept="image/png,image/svg+xml">
            {(props) => (
              <Button variant="default" size="xs" loading={setIcon.isPending} {...props}>
                Upload Picture
              </Button>
            )}
          </FileButton>
        )}
        {canEdit && policy.icon_url !== null && (
          <Button
            variant="default"
            size="xs"
            disabled={setIcon.isPending}
            onClick={() => {
              setProblem(null);
              setIcon.mutate({ id: policy.id, icon: null });
            }}
          >
            Use Outpost&rsquo;s
          </Button>
        )}
      </Group>
      {error !== undefined && (
        <Alert color="red" variant="light" mt="xs" icon={<IconAlertCircle aria-hidden />}>
          {error}
        </Alert>
      )}
    </Input.Wrapper>
  );
}
