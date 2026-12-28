// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Loader } from "@mantine/core";
import { IconAlertCircle } from "@tabler/icons-react";
import type { ReactNode } from "react";
import { ApiProblem } from "../api/problem";

export function ErrorAlert({
  children,
  color = "red",
}: {
  children: ReactNode;
  color?: "red" | "yellow";
}) {
  return (
    <Alert color={color} variant="light" icon={<IconAlertCircle aria-hidden />}>
      {children}
    </Alert>
  );
}

/** While something loads, or why it could not: `what` as in "The task". */
export function Pending({ what, error }: { what: string; error: Error | null }) {
  if (error === null) {
    return (
      <Center py="xl">
        <Loader size="sm" aria-label="Loading" />
      </Center>
    );
  }
  const missing = error instanceof ApiProblem && (error.status === 404 || error.status === 403);
  return (
    <ErrorAlert color={missing ? "yellow" : "red"}>
      {missing
        ? `${what} does not exist, or you cannot access it.`
        : `${what} could not be loaded. ${error.message}`}
    </ErrorAlert>
  );
}
