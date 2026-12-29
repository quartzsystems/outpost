-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- A company is its name, description, logo and sites. It has no type, no
-- status, no notes and no sidebar of its own, and nobody has favorites.
drop table company_favorites, company_visits;
alter table companies
    drop column type_id,
    drop column status_id,
    drop column quick_notes,
    drop column sidebar;
drop table company_types, company_statuses;
delete from settings where key = 'company_sidebar';
