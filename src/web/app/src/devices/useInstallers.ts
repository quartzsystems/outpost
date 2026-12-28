// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { useDebouncedValue } from "@mantine/hooks";
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { queryKeys } from "../api/queryKeys";
import {
  createEnrollmentToken,
  revokeEnrollmentToken,
  type CreateEnrollmentToken,
  type CreatedEnrollmentToken,
} from "./queries";

/** Typing a number of days or uses should not make a token for each digit. */
const SETTLE = 400;

type Outcome =
  | { key: string; created: CreatedEnrollmentToken }
  | { key: string; error: Error };

export interface Installers {
  pending: boolean;
  created: CreatedEnrollmentToken | null;
  error: Error | null;
}

/**
 * The installers for `request`, with a new enrollment token in them. When the
 * request changes, the token made for the last one is revoked unless a device
 * has used it. Null makes none. The last token stays when the caller goes:
 * its command may already be copied.
 */
export function useInstallers(request: CreateEnrollmentToken | null): Installers {
  const queryClient = useQueryClient();
  const key = request === null ? "" : JSON.stringify(request);
  const [settled] = useDebouncedValue(key, SETTLE);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const last = useRef<string | null>(null);

  useEffect(() => {
    let current = true;
    const refresh = () => queryClient.invalidateQueries({ queryKey: queryKeys.enrollmentTokens });
    const revoke = (id: string) => {
      // If this fails the token runs out by itself; it is listed under Tokens.
      revokeEnrollmentToken(id, true).then(refresh, () => undefined);
    };
    if (last.current !== null) {
      revoke(last.current);
      last.current = null;
    }
    if (settled !== "") {
      createEnrollmentToken(JSON.parse(settled) as CreateEnrollmentToken).then(
        (created) => {
          if (!current) {
            // Replaced before anyone saw it.
            revoke(created.token.id);
            return;
          }
          last.current = created.token.id;
          setOutcome({ key: settled, created });
          void refresh();
        },
        (error: unknown) => {
          if (current) setOutcome({ key: settled, error: error as Error });
        },
      );
    }
    return () => {
      current = false;
    };
  }, [settled, queryClient]);

  const answer = key !== "" && outcome?.key === key && settled === key ? outcome : null;
  return {
    pending: key !== "" && answer === null,
    created: answer !== null && "created" in answer ? answer.created : null,
    error: answer !== null && "error" in answer ? answer.error : null,
  };
}
