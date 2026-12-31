# Installing and uninstalling

Outpost runs on x86_64 Debian, Ubuntu, RHEL, AlmaLinux and Rocky Linux with systemd,
and needs PostgreSQL 15 or newer, on the same machine or elsewhere.

## Install and update

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/install.sh | sudo bash
```

The script downloads `SHA256SUMS`, its signature `SHA256SUMS.asc` and the package for
this distribution from the latest release. It checks the signature with `gpgv` against
the Outpost release key it carries, then the package's checksum, and installs it with
`apt-get` or `dnf`. A missing or bad signature, or no `gpgv` (package `gpgv` on Debian
and Ubuntu, `gnupg2` on RHEL), stops it before anything is installed. Run it again
to update; the configuration, the master key and all data are kept, and PostgreSQL is
not touched. `OUTPOST_VERSION=X.Y.Z` installs a particular release.

### Verifying a release by hand

The release key is `src/packaging/release-signing-key.asc` in the repository, with
fingerprint `83C1EE5ABDC66DCDCE73023274DA8AD67EF619CB`; `install.sh` and `uninstall.sh`
carry the same key. Take it from the repository (not from the release you are
checking), compare the fingerprint, and check the release with it:

```sh
gpg --show-keys release-signing-key.asc          # fingerprint as above
gpg --dearmor < release-signing-key.asc > release-key.gpg
gpgv --keyring ./release-key.gpg SHA256SUMS.asc SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS    # the files you downloaded
```

`gpgv` must print `Good signature from "Outpost releases (Quartz Systems)"`. If the
key is ever replaced, the change is announced in the release notes and
`CHANGELOG.md`, and the old key's revocation certificate is published.

### The database on a fresh install

On the first install, if `/etc/outpost/config.toml` has no `database_url`, the script
sets up PostgreSQL on this machine before it installs the package:

1. If no PostgreSQL server is running here, it installs the distribution's
   (`postgresql` on Debian and Ubuntu, `postgresql-server` on RHEL and its rebuilds,
   enabling the `postgresql:16` module stream on RHEL 8 and 9, whose default is older),
   initializes it where needed and starts it. A server older than 15 is refused.
   Where the system has it, `pg_trgm` (on RHEL in `postgresql-contrib`) makes searching
   thousands of devices faster; Outpost turns it on by itself when it is there at the
   update that brings the search, and does without it otherwise.
2. It creates a `outpost` role with a random password and a `outpost` database owned
   by it, and lets that role sign in with its password over `127.0.0.1` and `::1`
   (three lines at the top of `pg_hba.conf`, marked `# outpost: added by install.sh`).
   If a `outpost` database already exists and holds tables, or belongs to another role,
   it stops and installs nothing: that data would belong to another master key.
3. It installs the package, writes `database_url` into the configuration (mode 640,
   readable by the `outpost` group), runs `outpost migrate` and
   `systemctl enable --now outpost`.

The password is written only to `config.toml`; it is never printed. To use a database
elsewhere instead:

```sh
# Outpost connects to this database, migrates it and starts.
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/install.sh | sudo OUTPOST_DATABASE_URL='postgres://outpost:PASSWORD@db.example.com:5432/outpost?sslmode=verify-full' bash

# Outpost is installed only; set database_url yourself, then migrate and start.
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/install.sh | sudo bash -s -- --external-database
```

With `--external-database` the next steps are:

1. Set `database_url` in `/etc/outpost/config.toml`.
2. `sudo -u outpost outpost migrate`
3. `sudo systemctl enable --now outpost`

A database on another machine should be reached with `?sslmode=verify-full` at the
end of `database_url`, so the connection is encrypted and the server's certificate
and name are checked; add `&sslrootcert=/etc/outpost/db-ca.pem` when its certificate
comes from a private CA. With any weaker `sslmode`, or none (PostgreSQL's default is
`prefer`), `outpost serve` and `outpost migrate` log an error naming the host at
every start, and start anyway.

Either way, create the first administrator once the database is migrated:

```sh
sudo -u outpost outpost admin create --email you@example.com --first-name Ada --last-name Lovelace
```

Then set `public_url` to the address users will open, put a TLS-terminating reverse
proxy in front of `127.0.0.1:8090`, and `sudo systemctl restart outpost`.

### The reverse proxy

Outpost learns the client's address from `X-Forwarded-For`, but only on requests
whose TCP peer is in `trusted_proxies` (default `127.0.0.1` and `::1`, a proxy on the
same host). It takes the right-most address in the header that is not itself a
trusted proxy; from any other peer it ignores the header. The sign-in rate limit,
the audit log and the session list all use that address, so the proxy must **set**
the header to the address it received the connection from, not append to one the
client sent:

```nginx
# nginx, in the location that proxies to Outpost
proxy_set_header X-Forwarded-For $remote_addr;
proxy_set_header Host $host;
proxy_pass http://127.0.0.1:8090;

# Agents hold WebSocket connections, and the web UI an event stream.
proxy_http_version 1.1;
proxy_set_header Upgrade $http_upgrade;
proxy_set_header Connection $http_connection;
proxy_buffering off;
proxy_read_timeout 90s;
```

Every device keeps two connections open, and nginx uses two of its own for each.
Raise `worker_connections` (in `events`) and `worker_rlimit_nofile` to at least five
times the number of devices.

```caddyfile
# Caddy 2.5 or newer: reverse_proxy sets X-Forwarded-For from the connection and
# ignores what the client sent, unless the client is in Caddy's own
# trusted_proxies.
outpost.example.com {
    reverse_proxy 127.0.0.1:8090
}
```

A proxy on another machine (or a chain of them) is listed in `trusted_proxies` in
`/etc/outpost/config.toml`, as addresses or CIDR ranges, for example
`trusted_proxies = ["10.0.0.5", "fd00::/8"]`, or in `OUTPOST_TRUSTED_PROXIES`,
comma-separated. List only proxies: whoever is listed can claim any client address.
Without a proxy in front, or with Outpost reachable directly from clients, set
`trusted_proxies = []`.

For a proxy on another machine, Outpost must also listen where it can be reached, with
`listen = "0.0.0.0:8090"`. The install script opens no port in the firewall. AlmaLinux,
Rocky Linux and RHEL normally run `firewalld`, which blocks 8090. What is on that port is
not encrypted, so let in only the proxy, here `10.0.0.5`:

```sh
sudo firewall-cmd --permanent --add-rich-rule='rule family="ipv4" source address="10.0.0.5" port port="8090" protocol="tcp" accept'
sudo firewall-cmd --reload

# With ufw, on Debian and Ubuntu:
sudo ufw allow from 10.0.0.5 to any port 8090 proto tcp
```

`curl -m 5 http://OUTPOST-ADDRESS:8090/` on the proxy's machine shows whether it gets
through. If the proxy reaches Outpost through a router or VPN that hides its address, both
the rule and `trusted_proxies` need the address Outpost sees, which
`sudo ss -tn state established '( sport = :8090 )'` shows while a page is loading.

Installing `outpost` with `apt` or `dnf` directly does none of the database setup; it
behaves like `--external-database`.

Back up `/etc/outpost/master.key`. Without it, stored secrets cannot be decrypted,
and Outpost refuses to start against a database set up with a different key.

Keep the host's clock synchronized (NTP, for example `systemd-timesyncd` or
`chrony`). Two-factor codes are valid for 30 seconds, with one step of drift either
side; a clock more than about a minute off rejects every code.

### A user who forgot their password

An administrator or user manager gives them a temporary password from the user's
edit page, under Users. If no administrator can sign in, set one on the server:

```sh
sudo -u outpost outpost admin reset-password --email you@example.com
```

It asks for the password twice (the instance's password policy applies), signs the
user out everywhere and writes a `user.password_reset` audit entry. They must choose
their own at the next sign-in, and the temporary one stops working after 7 days.

### A user locked out of two-factor authentication

An administrator can reset another user's two-factor authentication from the user's
edit page, under Users. If no administrator can sign in, reset it on the server:

```sh
sudo -u outpost outpost admin reset-mfa --email you@example.com
```

This turns off the user's authenticator and recovery codes, signs them out
everywhere and writes an `mfa.reset` audit entry. They sign in with their password
alone afterwards; if the instance requires two-factor authentication, they set it up
again right away. It needs the database but not the master key.

### Rotating keys

Users' authenticator secrets and the SMTP password are encrypted with a key kept in
the database, the `auth` instance key. Another, `commands`, encrypts the key that signs
what devices are to do, and the values of secret parameters. The master key in
`/etc/outpost/master.key` wraps both. `outpost keys` replaces any of them. Each command
stops if Outpost is running, does everything in one transaction, checks that what it
wrote opens with the new key before committing, and writes an audit entry (counts
only). Take a database backup first.

```sh
sudo systemctl stop outpost

# The master key file may have been copied or exposed: make a new one.
sudo -u outpost outpost keys rotate-master --new-key-file /etc/outpost/master.key.new
# Then set master_key_file = "/etc/outpost/master.key.new" in
# /etc/outpost/config.toml, back the new file up, and delete the old one.

# The auth key may be known (a database dump together with the master key leaked):
# make a new one and seal everything it protected with it.
sudo -u outpost outpost keys rotate-instance --purpose auth

# The same for what signs commands. Devices get the new key when they connect, signed
# with the one before.
sudo -u outpost outpost keys rotate-instance --purpose commands

sudo systemctl start outpost
```

`rotate-master` creates the new file with mode 0600 and never overwrites an existing
one. The old key no longer opens anything afterwards, so Outpost will not start until
`master_key_file` points at the new file. Rotation does not re-encrypt backups made
before it: they still need the old key, so keep it with them, or retire them too.

## Devices

Agents run on Windows and Linux on x86_64, and on macOS 12 or newer on Apple silicon and
Intel. Each device gets two services: `outpost-agent` and `outpost-remote-agent`.

Where a **Communicator** policy says so, `outpost-agent` also shows an icon in the tray of
everybody who is signed in. That program runs with the person's own rights, and is gone when
the agent is. On Linux the desktop needs a place for such icons: GNOME has none without its
AppIndicator extension, which Ubuntu brings along. Where there is no icon although there
should be one, the device's **Settings** say why.

### Before the first one

- Set the **site URL** under Settings, General, Branding. It must start with
  `https://` and have no path: devices connect to it. If you change it later, devices
  that are online follow by themselves once the new address answers; keep the old one
  working until they have.
- The certificate must be one the devices trust. A private certificate authority works
  if it is in each device's system trust store. There is no option to skip the check.
- The reverse proxy must pass WebSocket connections (see above; Caddy does by itself).
- Each device belongs to a site: add at least one to the company, under Sites.

### Adding a device

Open **Endpoints, Devices**, then **Manage, Download Agent**. Choose the company and the
site; the dialog then shows, for Windows, Mac and Linux:

- a **script**: one line to paste into a terminal with administrator or root rights.
  It installs without asking anything and suits a deployment tool;
- an **installer** to download and run by hand. It knows the server from its own file
  name, so do not rename it.

Both hold an enrollment token, good for 7 days and any number of devices unless you
choose otherwise under Options. Anyone who has it can add devices to that site, so
treat it as a password; the **Tokens** tab lists and revokes them. Revoking one
does not affect devices already added.

The installers are **not yet signed** by Microsoft or Apple. Windows SmartScreen warns
about a downloaded installer (More info, Run anyway), and macOS does not open it by
double-click. The script works on both without a warning.

The installer can also be run with everything given:

```sh
sudo ./outpost-setup install --silent --url https://outpost.example.com --token TOKEN
```

Installing again on the same machine replaces the agents and keeps the device.

### Monitoring

Every device has an **Endpoint policy**: which checks run on it and which features it
has. It comes with the **package** of the device's site. Until you make others, every site
has the Default package, and with it the Default policy. It warns about CPU or memory above
90% for 15 minutes, and raises a critical alert when the system volume has under 10% free,
any volume under 5%, or a server has been offline for 5 minutes. The checks cannot be
changed in the web UI for now; a new policy starts with those of the default one. Policies
and Packages are under Endpoints; a company's Sites tab says which package each site has.

- **Email.** Enter who is to get it under Settings, Alerts. It uses the mail server set up
  under Settings, General, Email, and is sent for critical alerts only unless you choose
  otherwise.
- **History** is kept for 30 days; Settings, Alerts changes that. Expect about 7 GB for
  every 100 devices in 30 days. Lowering it frees the space within an hour.
- While a device cannot reach the server it goes on measuring and checking, and delivers
  up to seven days of it afterwards.

### Hypervisors

An agent on Proxmox VE (8 or 9), or on Windows Server with the Hyper-V role, makes its device
a **Hypervisor**. There is nothing to set up, and no password of the hypervisor's to give: the
agent asks locally. The device's page lists its virtual machines and containers under
**Virtual Machines**; Outpost does not start, stop or change them.

A virtual machine with an agent of its own is a link there. Outpost knows it by its system
UUID, or else by a hardware address that no other device has. If one has an agent and no link:

- Its agent is older than this feature and has not updated itself yet.
- It was copied from another one together with its UUID, so that two devices say they are the
  same. Neither gets a link until one of them has a UUID of its own (in Proxmox VE under
  Options, SMBIOS settings).
- You may not see that device: then only its name is there.

The name of a guest's operating system comes from Proxmox VE's guest agent or Hyper-V's
integration services inside it; without one, Proxmox VE knows only what its settings say. Right after
an agent starts on a Proxmox VE host it can take a while until all are known: one is asked every half
minute.

### Tasks and terminals

Tasks, under Automations, are Bash, Batch or PowerShell scripts, or built row by row in
the Script Editor. They and terminals run as the system account: SYSTEM on Windows, root
on macOS and Linux. Whoever may change or run them has full control over the devices, so
look at who has these permissions under Settings, Roles:

| Permission | Lets them | Built-in roles that have it |
|---|---|---|
| `scripts.manage` | write and change tasks; needs access to all companies | Administrator, Manager |
| `scripts.run` | run and schedule tasks on devices of their companies | Administrator, Manager, Technician |
| `terminal.connect` | open a terminal on devices of their companies | Administrator, Manager, Technician |

- The policy of a device has switches for **Scripts** and **Terminal**. The device itself
  keeps to them, whatever the server sends.
- A task runs once. A device that is offline runs it when it returns, within 24 hours
  unless you choose otherwise.
- Secret parameters are encrypted, never shown again and replaced with `***` in the
  output. A script can still pass them on, or print them in another form.
- Output is kept for 90 days; Settings, Tasks changes that. Task History itself is kept.
- Devices added before this version get the server's command key once their agent has
  updated itself; tasks wait until then.
- Terminals are WebSocket connections, which the reverse proxy must pass (see above).

### Remote desktop

See and use the screens of a Windows device, or of one with Linux and X11 (see
[Remote desktop on Linux](#remote-desktop-on-linux)), from a computer with Windows or Linux. The
device needs nothing beyond its agents. What a device cannot do is disabled in the viewer and says
why. **Windows Server** has no H.264 until Media Foundation is added;
sessions work without it, but are smoother with it. Add it once, with administrator rights,
and restart if it says so:

```powershell
Install-WindowsFeature Server-Media-Foundation
```

Start a session with **Remote > Remote Desktop**, on the Devices page or the device's own.
The first time on your own computer there is no **Outpost Viewer** yet to answer: after a few
seconds the page offers it for download, for your own system first.

- **Windows**: `https://your-outpost/download/viewer/windows`. Open it once and try again. It
  stores itself for your user, needs no administrator, and from then on opens by itself when
  you start a session. It updates itself with the server. It is **not yet signed** by
  Microsoft, so Windows SmartScreen warns about the download (More info, Run anyway).
- **Linux** (x86_64, glibc 2.28 or later, so Debian 10, Ubuntu 20.04, RHEL 8 and what came after):
  a package from `/download/viewer/linux.deb` or `/download/viewer/linux.rpm`, or one file from
  `/download/viewer/linux` that needs nothing installed. Make that file executable and open it
  once (`chmod +x outpost-viewer && ./outpost-viewer`): it stores itself for your user under
  `~/.local/share/outpost` and updates itself with the server. The viewer from a package tells
  you when the server has a newer one, and where. Without a graphics driver the picture is
  drawn by the processor, which is slow.
- **macOS**: not yet; see [Remote desktop on macOS](#remote-desktop-on-macos).

- A session shows the device's screens as somebody sitting there sees them, also the
  sign-in screen, the lock screen and elevation prompts. Nothing at the device says that
  somebody is connected, for now.
- Point at an icon of the toolbar to open its panel; it closes when you leave it. A click keeps
  it open until you click the icon again, click the picture or press Esc.
- **View** has the monitors, all at once or one of them, each of which can be popped out into
  a window of its own; the quality; the zoom; and the logon sessions on the device. Choosing a
  disconnected logon session puts it on the device's own screen while you look at it. That is
  not possible while somebody else is using the screen.
- **Essentials** has what you can do to the device. **Block Guest Input** and **Blank Guest
  Monitor** keep whoever is there from typing and from seeing what you do. Somebody there can
  end the first with Ctrl+Alt+Del, and its switch then goes off. Do not rely on the second for anything secret: if it
  cannot be kept up, it goes off and the viewer says so. It needs Windows 10 version 2004 or
  later. Everything you switch on is undone when the session ends, however it ends.
- **Share Clipboard** is on from the start: text you copy on one side, up to 1 MB, and
  pictures, up to 20 MB, can be pasted on the other. What was copied before you connected is not sent, nor what a password
  manager marks as not to be kept.
- **File Transfer** sends files and folders to the device and receives them from it, of any
  size. You can also drop them onto the picture: on the device's desktop, a folder's window
  or a folder's icon they go right there. Anywhere else you are asked for the folder. A card
  in the corner says how far they are; click it for all transfers. They are read and written on
  the device with the system account's rights. A transfer goes on by itself after a lost
  connection or Reboot and Reconnect, and leaves nothing half written when it ends for good.
- **Manage Credentials**, under Essentials: **Prompt For Storage** keeps a user name and
  password on that device, for you only, and **Send To Screen** types them into its sign-in
  screen, lock screen or elevation prompt. They are encrypted on the device and never reach
  the Outpost server; nobody can read them out again. The device's **Remote Sessions** tab
  says who has some stored, and somebody with `devices.manage` can have them forgotten.
  Removing or archiving the device's agent removes them too.
- **Activate Remote Printing**, under Essentials, adds the printer **Outpost Remote Printer**
  to the device. What is printed to it during the session appears in the viewer, to print on
  your own printer or save as PDF. It uses **Microsoft Print to PDF**, which Windows has unless
  somebody removed that feature; then the switch says so. Documents printed at the same
  moment arrive about 10 seconds apart.
- **Share My Desktop**, under View, shows one of your monitors or windows to whoever is at the
  device. They can only look, and can close it. Your viewer's own windows are left out. Where
  your own desktop is one of Wayland's, it asks you itself what to show, and leaves out nothing.
- **Capture** takes a screenshot of a monitor at full resolution, to a file or your clipboard.
  **Sound** plays what the device plays, and is off until you switch it on. **Information**
  says what the device and the session are.
- **Reboot and Reconnect** restarts the device and brings the picture back by itself, for which
  the device has 10 minutes. It also needs the permission `devices.manage`. **To Safe Mode**
  starts Windows in safe mode with networking, once. It is refused if the device has no
  network that works there, or if BitLocker protects its disk.
- One person at a time can be connected to a device. The Devices page marks a device that
  somebody is connected to, and its **Remote Sessions** tab says who was, when and how it
  ended, and can end one that runs. A session whose connection is lost
  goes on if it is back within 30 seconds.
- A session's page, opened from that tab, lists what was used in it and when, and every file
  that was transferred, with its size and SHA-256. Transfers are in the Activity Logs too.
- Keys such as Alt+Tab and the Windows key go to the device while its window is in front.
  Ctrl+Alt+Shift+Q gives them back to your computer; clicking the picture passes them on
  again. Ctrl+Alt+Del is under Essentials. A Wayland desktop may keep its own shortcuts: the
  viewer then says so once, and Essentials has buttons that send them.
- The policy of a device has a switch for **Remote Access**; turning it off ends a session
  within seconds. The permission is `remote.connect`.
- What is shown and typed is encrypted between viewer and device: neither your reverse
  proxy nor Outpost itself can read it. That does not protect from somebody who controls the
  Outpost server, who could connect to devices anyway.
- Sessions are WebSocket connections, which the reverse proxy must pass (see above). Expect
  1 to 10 Mbit/s while the screen changes, 30 at most, and next to nothing while it does not.
  All of it goes through the server.

**If typing does nothing on the device**, point at the picture: a line at the bottom says why
keys stay on your computer, if they do. The statistics, under View, count the keys that were
sent and those the device has confirmed. If the second number stays behind the first, look at
the device; if the first does not rise, look at the viewer. For more, have both write down the
way of each key. Neither ever writes down which key it was.

```powershell
# On your computer. Close the browser and open it again before you start the session.
$user = [EnvironmentVariableTarget]::User
[Environment]::SetEnvironmentVariable("OUTPOST_LOG", "error,window=debug,outpost_viewer=debug", $user)
[Environment]::SetEnvironmentVariable("OUTPOST_LOG_FILE", "$env:TEMP\outpost-viewer.log", $user)
# Afterwards:
[Environment]::SetEnvironmentVariable("OUTPOST_LOG", $null, $user)
[Environment]::SetEnvironmentVariable("OUTPOST_LOG_FILE", $null, $user)

# On the device, as administrator. Its log is in C:\ProgramData\Outpost.
$service = "HKLM:\SYSTEM\CurrentControlSet\Services\OutpostRemoteAgent"
New-ItemProperty $service Environment -PropertyType MultiString -Value "OUTPOST_LOG=debug"
Restart-Service OutpostRemoteAgent
# Afterwards:
Remove-ItemProperty $service Environment
Restart-Service OutpostRemoteAgent
```

#### Asking whoever is at the device

A **Communicator** policy, under Policies & Packages, says what the person at a device sees of a remote
session. Without one they see nothing and are not asked.

- **Ask For Permission**: *When someone is signed in* leaves out the login screen and a locked screen;
  *Always* asks there as well, and since nobody can answer, **Without An Answer** decides.
- Until they press **Allow** the viewer shows that it waits, and nothing leaves the device. Another
  person's logon session on the same device is asked for by itself.
- The question is answered with the mouse, not with the keyboard.
- With **Person May End The Session** there is a button on the banner and an entry in the tray's menu.
- An agent from before this cannot ask. Outpost starts no session with it while the policy asks, and
  says "Needs a newer agent to ask for permission."
- A Wayland desktop asks its own question as well the first time; see below.

The answer is part of the session's record under **Remote Sessions**.

#### Remote desktop on Linux

The device needs a desktop, x86_64 and systemd. The device's page says under **Outpost Remote
Agent** whether its screen can be shown now. What happens depends on what draws the desktop:

- With **X11** nobody at the device is asked, and the login screen is shown as well, so you can sign
  in from there.
- With **Wayland** the desktop asks whoever is signed in, once, and remembers the answer for that
  account; see [below](#devices-with-wayland). Its login screen cannot be shown.

- **"This device has no desktop"**: it is a server without one. Use **Remote > Terminal**.
- **"The device shows a text console now, and not its desktop"**: somebody switched to one with
  Ctrl+Alt+F3 or the like, or the desktop is not running. Use the Terminal, where
  `systemctl status display-manager` says more.
- **Files** you send belong to whoever owns the folder they go to. Files dropped onto the desktop go
  to its folder; anywhere else you are asked for one.
- **Block Guest Input** takes the device's mice and keyboards away from its desktop. Ctrl+Alt+F1 to
  F12, which the system itself listens to, may still switch to a text console.
- **Blank Guest Monitor** is not possible: X would leave the screens dark if the session ended
  unexpectedly.
- **Send To Screen** types a user name, Tab and a password into the window that has the focus. On a
  login or lock screen it types only the password: choose the user there first.
- **Lock Screen**: use the desktop's own keys, mostly Super+L.
- There is no safe mode, and no remote printing yet.
- Pictures are encoded by the graphics adapter, as **H.264**, where the system has VA-API with a
  driver that encodes: `libva2`, `libva-drm2` and `mesa-va-drivers` or `intel-media-va-driver` on
  Debian and Ubuntu, `libva` and `mesa-va-drivers` or `libva-intel-media-driver` on Fedora. Some
  distributions leave H.264 out of these packages and have it in others: `vainfo` lists
  `VAProfileH264` with `VAEntrypointEncSlice` or `VAEntrypointEncSliceLP` where it is there. NVIDIA's own
  driver has none. Without it the processor encodes them, as **Outpost Tiles**, which needs nothing
  installed. **Statistics** in the viewer says which of them a session uses.
- The logs: `journalctl -u outpost-remote-agent`. Its sessions run in a unit of their own,
  `outpost-remote-agent-worker`, which has the rights to reach desktops and files that the
  service itself does not.

##### Devices with Wayland

A Wayland desktop shows its screens to a program only if somebody at the device allows it. The first
session with an account waits up to a minute for that, and the viewer says so. The desktop
remembers the answer, and the next sessions begin at once.

With several monitors, GNOME's question shows each of them: choose all that are to be seen. The
cursor then follows a little later than on other devices, as GNOME sends it within the picture.

- **GNOME** (Ubuntu, Debian, Fedora Workstation) has a switch in its question, **Allow Remote
  Interaction**, that is off at first. Without it you only see the screen, and the next session asks
  again. Leave **Remember This Selection** on. GNOME has no way to allow this beforehand, so
  somebody has to answer once, for each account. When its screen locks, GNOME ends what looks at
  it: a locked device can be shown again once somebody has unlocked it there.
- **KDE Plasma** asks as well, and can be told beforehand not to. Run this as the account that
  signs in, or in a script for each of them:

  ```sh
  flatpak permission-set kde-authorized remote-desktop "" yes
  ```

  That is a setting of KDE's own. It allows every program of that account that is not in a sandbox to
  see and control its screen, not just Outpost. `flatpak permission-remove kde-authorized
  remote-desktop ""` takes it back. It needs the package `flatpak`, but no application from there.
- **"Waiting for someone at the device to allow this"**, and nobody can: where the login screen
  offers it, choose the session with **X11** or **Xorg** in its name. A login screen can itself be one of
  Wayland's: for GDM, set `WaylandEnable=false` below `[daemon]` in `/etc/gdm3/custom.conf` (Debian,
  Ubuntu) or `/etc/gdm/custom.conf`, and restart. Newer versions of GNOME have no session for X11 any
  more. **Remote > Terminal** always works.
- **"This desktop has no portal that shows its screens"**: install the desktop's own,
  `xdg-desktop-portal-gnome` or `xdg-desktop-portal-kde`, with `pipewire` and `wireplumber`, and sign in
  again. Desktops built on wlroots, such as Sway, let their screens be seen but not controlled.
- **To be asked again**, remove the files in `/var/lib/outpost-agent/desktops`.
- **Block Guest Input** and **Blank Guest Monitor** are not possible. Files are never dropped into the
  window below the pointer: you are asked for the folder.
- Text you send is typed with the device's keyboard layout. The viewer says so if that has no key
  for some of the characters.
- When somebody at the device ends the sharing there, the session ends. So does a change of the
  monitors, on some desktops. The next session begins as usual.

#### Remote desktop on macOS

**Not available on macOS yet.** Both the viewer for Macs and remote desktop to them are built and
tested, but switched off in releases until Outpost has an Apple Developer membership: without
Apple's signature macOS would forget what somebody allowed with every update. Monitoring, tasks
and the Terminal work on Macs today. What follows is how it will be, on macOS 13 or later.

##### Allowing it on a Mac

macOS shows its screen, and gives its mouse and keyboard, to a program only once somebody has
allowed that on the Mac. No program can do it for them. In **System Settings > Privacy &
Security**, switch on **outpost-remote-agent** under

- **Screen Recording** (on newer versions **Screen & System Audio Recording**). Without it nothing can be shown,
  and the device's page says **Needs permission on the Mac: Screen Recording**.
- **Accessibility**. Without it the screen can only be looked at.

A small window on the Mac asks for both and opens the right place. An administrator's password may be
needed. It counts for every account and for the login window, and takes effect within seconds. Whoever
chooses **Later** is asked again a day later, or when the Mac has restarted.

**With device management** (MDM) an administrator can allow Accessibility for all Macs beforehand, with a
profile for Privacy Preferences Policy Control. Apple lets no profile allow Screen Recording: it can
only let people without administrator rights switch it on themselves, which `AllowStandardUserToSetSystemService`
does here. Install it through the device management; macOS ignores one that is opened by hand. `TEAMID` is
the ten characters that `codesign -d --verbose=2 /Library/Outpost/outpost-remote-agent` gives as
`TeamIdentifier`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadVersion</key><integer>1</integer>
  <key>PayloadIdentifier</key><string>com.example.outpost.privacy</string>
  <key>PayloadUUID</key><string>6C6E8B0E-6C0B-4C7B-9C39-2E5B0D3E7A11</string>
  <key>PayloadDisplayName</key><string>Outpost remote desktop</string>
  <key>PayloadScope</key><string>System</string>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.TCC.configuration-profile-policy</string>
    <key>PayloadVersion</key><integer>1</integer>
    <key>PayloadIdentifier</key><string>com.example.outpost.privacy.tcc</string>
    <key>PayloadUUID</key><string>0B2B6B57-6B3B-4B0E-8E5B-1B8A0A5C2F42</string>
    <key>Services</key><dict>
      <key>Accessibility</key><array><dict>
        <key>Identifier</key><string>/Library/Outpost/outpost-remote-agent</string>
        <key>IdentifierType</key><string>path</string>
        <key>CodeRequirement</key><string>identifier "systems.quartz.outpost.remote-agent" and anchor apple generic and certificate leaf[subject.OU] = "TEAMID"</string>
        <key>Authorization</key><string>Allow</string>
      </dict></array>
      <key>ScreenCapture</key><array><dict>
        <key>Identifier</key><string>/Library/Outpost/outpost-remote-agent</string>
        <key>IdentifierType</key><string>path</string>
        <key>CodeRequirement</key><string>identifier "systems.quartz.outpost.remote-agent" and anchor apple generic and certificate leaf[subject.OU] = "TEAMID"</string>
        <key>Authorization</key><string>AllowStandardUserToSetSystemService</string>
      </dict></array>
    </dict>
  </dict></array>
</dict></plist>
```

- **macOS 15 and later ask again**, about once a month, whether outpost-remote-agent may go on seeing
  the screen. Whoever is at the Mac chooses **Allow**. If nobody does, the next session may show
  nothing until somebody has.
- Newer versions may also ask at the Mac whether it may read what was copied, when the
  clipboard is shared. Under **Privacy & Security**, **Paste from Other Apps** remembers the answer.

##### What is different on a Mac

- The desktop of whoever is signed in is shown, its lock screen, and the login window. Others who are
  signed in behind it are listed but cannot be shown.
- **Lock Screen** takes the place of Ctrl+Alt+Del, which a Mac does not have.
- **Restart** warns if the Mac has **FileVault**: somebody then has to unlock it at its own keyboard
  before it is back.
- **Block Guest Input** is not possible: macOS lets what is typed at the Mac through wherever a
  password is asked for.
- There is no safe mode, and no remote printing yet.
- Credentials are kept sealed with a key in the Mac's own system keychain.
- The log: `/Library/Application Support/Outpost/outpost-remote-agent.log`.

##### The viewer on a Mac

Open the disk image from `/download/viewer/macos` and drag **Outpost Viewer** to Applications. It updates itself
with the server, or says where the newer one is if you may not change that folder.

macOS keeps some keys, such as Command+Tab, to itself. The first time you use the keyboard in a session it asks
whether Outpost Viewer may have them, under **Accessibility**. The viewer works without, and Essentials sends
those keys.

Keys go by their place, whatever is printed on them:

| On your Mac | On the device |
|---|---|
| Command | the Windows key; Command on a Mac |
| Option | Alt; Option on a Mac |
| Control | Ctrl |
| Delete, Forward Delete | Backspace, Delete |
| Help, or Insert on other keyboards | Insert |
| Clear, on the number pad | Num Lock |
| F13, F14, F15 | F13, F14 and F15; for Print Screen use a keyboard that has it |
| the key left of 1, and the one beside the left Shift | the same places |
| Control+Option+Shift+Q | nothing: it gives the keyboard back to your Mac |

From a computer with Windows or Linux to a Mac it is the other way round: the Windows key is Command and Alt is
Option. Print Screen, Scroll Lock and Pause are F13, F14 and F15 there.

### Patching

Outpost can keep Windows devices up to date. It does nothing to a device's updates until
you turn it on:

1. Under Endpoints, Policies, add a **Desktop Updates** or a **Server Updates** policy, and
   turn on **Enable Update Automation**. Look at its schedules: a new policy installs
   every day (desktops) or every Sunday (servers) from 01:00 to 04:00, in the device's own
   time, and restarts in the hour after that if an update needs it.
2. Under Endpoints, Packages, put it into a package, and assign that to sites.

- While automation is on, Windows installs nothing by itself, unless the policy says it
  may. Turning automation off, giving the site another package, archiving the device or
  removing the agents puts every setting of Windows Update back to what it was. A device
  that is offline does so when it next connects, or when the agents are removed.
- Devices get their updates from where they already do: Microsoft, or your WSUS server.
  Outpost neither stores nor passes on any.
- Where a domain sets the same settings, the domain wins, and the device's Patching tab
  says so. Take the device out of that domain policy, or both may install updates.
- **Exclusions**, under Patching, keep a KB from being installed on the companies, sites,
  groups or devices you choose. It is still listed, and can be installed by hand.
- With **Auto Update** on and **Auto Reboot** off, Windows does not restart while someone
  is signed in, but may when nobody is. Leave Auto Update off, as it is by default, to be
  sure that only the policy restarts a device.
- Update History is kept for a year.

| Permission | Lets them | Built-in roles that have it |
|---|---|---|
| `policies.manage` | change policies and packages, with access to all companies; give a site of their companies another package | Administrator, Manager |
| `patching.manage` | assess, install by hand and exclude, for their companies | Administrator, Manager, Technician |
| `devices.manage` | restart devices of their companies | Administrator, Manager, Technician |
| `device_groups.manage` | make and change groups of devices, under Endpoints, Groups | Administrator, Manager, Technician |

macOS and Linux devices are left alone.

### Updates of the agents

Agents update themselves to the server's version within about 10 minutes of a server
update. If a new version cannot connect, the device goes back to the one before by
itself, and Activity Logs says so.

### Removing a device

On the device, with administrator or root rights:

| System | Remove with |
|---|---|
| Windows | Settings, Apps, Installed apps, Outpost; or `"C:\Program Files\Outpost\outpost-setup.exe" uninstall --silent` |
| macOS | `sudo /Library/Outpost/outpost-setup uninstall` |
| Linux | `sudo /opt/outpost-agent/outpost-setup uninstall` |

This removes both services and everything they stored, credentials for remote sessions
included. On Windows it first puts Windows
Update's settings back to what they were, with or without a connection; if it cannot, it
says why and removes nothing. The device stays in the list as
offline; **Archive** on its page takes it off. Archiving also locks the device out: its
agents are disconnected and refused, even if they are still installed.

| System | Programs | Identity and logs |
|---|---|---|
| Windows | `C:\Program Files\Outpost` | `C:\ProgramData\Outpost` |
| macOS | `/Library/Outpost` | `/Library/Application Support/Outpost` |
| Linux | `/opt/outpost-agent` | `/etc/outpost-agent`, `/var/lib/outpost-agent`; logs in the journal |

A copy of `device.toml` lets another machine pose as the device. Leave it out of
images: install the agents after a machine is cloned, not before.

## Uninstall

### Keep the data (default)

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/uninstall.sh | sudo bash
```

Stops and disables `outpost.service` and removes the package. It keeps:

- `/etc/outpost/config.toml` and `/etc/outpost/master.key`
- `/var/lib/outpost`
- the `outpost` system user and group
- the database

Installing again brings everything back as it was. If Outpost is not installed, the
script says so and exits successfully.

### Delete everything

```sh
curl -fsSL https://github.com/quartzsystems/outpost/releases/latest/download/uninstall.sh | sudo bash -s -- --delete-data
```

This cannot be undone. The script first lists what it will delete, naming the database
and its host (never the password), and asks you to type `delete`. It reads the answer
from the terminal even when piped from `curl`. Without a terminal it refuses unless
`--yes` is given. Then, in order:

1. It stops and disables the service.
2. It drops the database while the package and configuration are still present.
   - `outpost db drop --yes` connects to the `postgres` maintenance database with the
     configured credentials and runs `DROP DATABASE "<name>" WITH (FORCE)`. This
     works when the configured role owns the database.
   - If that role may not drop it and the server is on this machine (`localhost`, a
     loopback address or a socket), the script runs the same statement as the
     `postgres` OS user through `runuser -u postgres -- psql`.
   - Otherwise, if the database is reachable, `outpost db wipe --yes` drops every
     object Outpost created. The data is gone, but the empty database remains, and the
     summary says that a PostgreSQL superuser has to drop it.

   If the database cannot be reached, the script stops here and removes nothing.
3. It purges the package.
4. It deletes `/etc/outpost` (including `master.key`) and `/var/lib/outpost`.
5. It removes the `outpost` system user and group.

It ends with a summary of what was removed.

It never drops the PostgreSQL role, never uninstalls PostgreSQL, never edits
`pg_hba.conf`, and never touches any database other than the one named in
`database_url`. A PostgreSQL that `install.sh` set up therefore stays installed, with
the `outpost` role and its `pg_hba.conf` lines; remove them yourself if you no longer
need them. The name must be a plain
identifier, and `postgres`, `template0` and `template1` are refused.

| Flag | Meaning |
|---|---|
| `--delete-data` | Delete the data as described above |
| `--yes` | Do not ask for confirmation |
| `--skip-database` | With `--delete-data`: delete only the local files and leave the database, which keeps its data (for a database that cannot be reached) |
| `--help` | Usage |

### `outpost db`

The uninstaller uses these commands. Both destructive commands refuse to run without
`--yes` or while `outpost.service` is active.

| Command | Does |
|---|---|
| `outpost db info` | Prints the configured database's name, host, port and role as `key=value` lines |
| `outpost db drop --yes` | Drops the configured database |
| `outpost db wipe --yes` | Drops every object in the database's `public` schema in one transaction, leaving it empty |

Exit codes: `0` done, `1` other failure, `2` refused (no `--yes`, or a protected or
invalid name), `3` permission denied, `4` unreachable, `5` the service is running.
