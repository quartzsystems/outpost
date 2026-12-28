// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Stack, Text, Title } from "@mantine/core";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { usePageTitle } from "../components/usePageTitle";
import { companyQueryOptions, type CompanyDetail } from "./queries";

/**
 * The company of the page being shown, from the address. Only for pages
 * below /companies/$shortId. (Not `from` that route: the route's own
 * options use this, and the types would go round in a circle.)
 */
export function useCurrentCompany(): UseQueryResult<CompanyDetail> {
  const { shortId } = useParams({ strict: false });
  return useQuery(companyQueryOptions(shortId ?? ""));
}

/** Sets the tab title to the company's name and, below Home, the page's. */
export function useCompanyPageTitle(page?: string): void {
  const name = useCurrentCompany().data?.name ?? "Company";
  usePageTitle(page === undefined ? name : `${page} — ${name}`);
}

/** The breadcrumb for a company: its name. */
export function CompanyCrumb(): string {
  return useCurrentCompany().data?.name ?? "Company";
}

/** One page of a company, under the company's own heading. */
export function CompanyPage({ title, children }: { title: string; children: ReactNode }) {
  useCompanyPageTitle(title);
  return (
    <Stack gap="md">
      <Title order={2} size="h3">
        {title}
      </Title>
      {children}
    </Stack>
  );
}

/** A page of a company that is not built yet. */
export function CompanyPlaceholder({ title }: { title: string }) {
  return (
    <CompanyPage title={title}>
      <Text c="dimmed">This section is not built yet.</Text>
    </CompanyPage>
  );
}
