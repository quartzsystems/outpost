// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

import { Alert, Center, Divider, Loader, Stack } from "@mantine/core";
import { useQuery } from "@tanstack/react-query";
import { IconAlertCircle } from "@tabler/icons-react";
import { createFileRoute } from "@tanstack/react-router";
import { ActivityFeed } from "../../../../companies/home/ActivityFeed";
import { HomeHeader } from "../../../../companies/home/HomeHeader";
import { Sites } from "../../../../companies/home/Sites";
import { QuickNotes } from "../../../../companies/home/QuickNotes";
import { homeQueryOptions } from "../../../../companies/home/queries";
import {
  useCurrentCompany,
  useCompanyPageTitle,
} from "../../../../companies/CompanyPage";

export const Route = createFileRoute("/_app/companies/$shortId/")({
  // The home page has its own header, with the star and Edit.
  staticData: { crumb: "Home", companyHeader: false },
  component: CompanyHome,
});

/**
 * A company's home: its name, status and type; its Quick Notes;
 * its sites; and who changed what lately.
 */
function CompanyHome() {
  useCompanyPageTitle();
  const { shortId } = Route.useParams();
  const company = useCurrentCompany().data;
  const home = useQuery(homeQueryOptions(shortId));
  if (company === undefined) return null;

  return (
    <Stack gap="lg">
      <HomeHeader company={company} />
      {home.error !== null && (
        <Alert color="red" variant="light" icon={<IconAlertCircle aria-hidden />} maw="40rem">
          The home page could not be loaded. {home.error.message}
        </Alert>
      )}
      {home.isPending && (
        <Center py="xl">
          <Loader size="sm" aria-label="Loading" />
        </Center>
      )}
      {home.data !== undefined && (
        <>
          <QuickNotes
            companyId={company.id}
            notes={home.data.quick_notes}
            canEdit={home.data.can_edit_quick_notes}
          />
          <Divider />
          <Sites sites={home.data.sites} />
          <Divider />
          <ActivityFeed company={shortId} />
        </>
      )}
    </Stack>
  );
}
