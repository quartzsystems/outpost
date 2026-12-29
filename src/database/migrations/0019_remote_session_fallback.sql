-- Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
-- licensed under the terms of the MIT license which can be found in the
-- root directory of this project.

-- Which side of a remote desktop session has no H.264, so that Outpost's own
-- codec was used; empty if neither lacks it.
alter table remote_sessions
    add column lacks_h264 text not null default ''
        check (lacks_h264 in ('', 'device', 'viewer'));
