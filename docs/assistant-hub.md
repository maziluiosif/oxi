# Assistant hub failover

## Setup

Use one desktop to manage the group. Configure it after all participating
daemons support `assistant.sync_export` and `assistant.sync_import`. Back up
the assistant session directory and assistant data on each host first. Once
written, memory and schedule files include deletion records that older
builds cannot read.

In **Settings → General → Assistant hub**, add trusted servers in priority
order. For example, use the following settings on the laptop.

```json
{
  "assistant_hosts": ["manus-mac-mini", "backup", "local"],
  "assistant_manual_failover": false,
  "assistant_cron_secondary": null
}
```

- An empty list follows the current server. A legacy `primary_assistant_host`
  becomes a single entry. Add standbys explicitly. The first sync merges
  existing assistant content in both directions. Each listed host receives
  chat content including attachments, saved memory and scheduled prompts.
- Keep the desktop running to refresh standbys, normally once per minute.
  The desktop relays snapshots over its authenticated daemon connections.
  Android uses paired endpoints and learns names and priority from the
  servers. Pair each reachable machine separately. The desktop's `local`
  entry means that computer, never the phone.
- Automatic switching waits for 28 seconds of unavailability and an idle
  conversation. **Use fallback now** selects an available standby. **Sync now**
  retries reconciliation and releases a manual selection. An active reply,
  draft or sync error can delay returning to primary.
- In the assistant's **Home** tab on fallback, **Run fallback tasks on** directs new
  `start_work` requests to a connected server. Use a project name known on
  that machine. Keep the desktop connected to relay the request and its
  report. If the desktop closes, reselect the task host to resume polling.
  Check the project before retrying an interrupted task. A lost receipt
  never authorizes starting a second copy automatically.
- Each daemon persists its role. Removing a standby from the list stops
  future mirroring. Its local copies remain and it stays a standby until
  explicitly assigned another role.

## Optional automatic schedules

Leave secondary schedules off unless one always-on server can probe the
primary. Select that server and set `assistant_primary_probe` to an IP and
TCP port reachable from the secondary, for example `100.64.0.10:47811`
when that is the primary's phone listener. No credentials are sent by the
probe. Wait for a successful sync and a successful probe.

A secondary needs 15 minutes of timeouts and a fresh timeout before a run.
A response, a connection refusal, or an ambiguous network error vetoes
execution. Restarting the secondary resets verification and the timer.
When changing the designated secondary, wait for the old host to acknowledge
deactivation. An offline host can retain its previous configuration.

A network partition can leave the primary running. Merging the latest run
time prevents replay after reconciliation but cannot undo external actions
already taken on both machines. Use idempotent jobs only.

## Smoke test after maintenance

1. On disposable hosts, create a memory and a harmless paused schedule.
   Sync twice and verify both standbys show one copy of each.
2. Disconnect the client from primary while idle. Check the banner, edit
   the memory, delete the schedule, and run a test task on another host.
3. Rotate the primary chapter independently. Reconnect and verify that
   the offline report is searchable by its handoff id, the schedule stays
   deleted and a second sync produces no additional messages.
4. Repeat with the paired phone and an active reply. Confirm that the
   route stays fixed during the reply. Test optional schedules separately
   using a disposable primary and a harmless job.
