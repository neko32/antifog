# Cateye Chat Hub API

The hub is a Slack-like, in-memory chat server (`cateye hub`). All `/api/*` endpoints require

```
Authorization: Bearer <CATEYE_HUB_TOKEN>
```

The token is compared in constant time. Missing or wrong tokens return `401 {"error":"unauthorized"}`.
Request bodies are limited to 16 KiB (`413` beyond that). The default bind address is `127.0.0.1:7878`.

## Data types

### ChatMessage

```json
{
  "id": 42,
  "channel": "db-team",
  "author": "alice",
  "text": "Confirmed: disk at 100%",
  "ts": "2026-11-29T14:32:05.123Z"
}
```

| Field | Type | Constraints |
|---|---|---|
| `id` | u64 | assigned by the hub, strictly increasing |
| `channel` | string | `^[a-z0-9][a-z0-9_-]{0,31}$` |
| `author` | string | 1–32 chars after trimming, no control characters |
| `text` | string | 1–4000 chars, control characters (except `\n`) stripped |
| `ts` | RFC 3339 timestamp (UTC) | set by the hub |

### Error

```json
{ "error": "invalid channel name: \"BAD NAME\"" }
```

## Endpoints

### `GET /health`
No authentication. Returns `200 ok`.

### `GET /api/channels`
Lists channels that currently have messages.

```json
[{ "name": "db-team", "messages": 12, "last_id": 57 }]
```

### `GET /api/messages?since={id}&limit={n}`
Returns messages from all channels with `id > since`, oldest first.

| Query | Default | Range |
|---|---|---|
| `since` | `0` | u64 |
| `limit` | `100` | clamped to 1–1000 |

### `GET /api/channels/{channel}/messages?since={id}&limit={n}`
Same as above, restricted to one channel. Returns `400` if the channel name is invalid.

### `POST /api/channels/{channel}/messages`
Posts a message.

Request:
```json
{ "author": "bob", "text": "PagerDuty: db-primary-01 disk usage 100%" }
```

Responses:

| Status | Meaning |
|---|---|
| `201` | Created. The body is the stored `ChatMessage` |
| `400` | Invalid channel name |
| `401` | Unauthorized |
| `413` | Body larger than 16 KiB |
| `422` | Invalid `author` / `text` (fails newtype validation) |

### `GET /api/stream?since={id}` (WebSocket)
A firehose of every new message across all channels, sent as one JSON `ChatMessage` per text frame.

- Without `since`, the stream sends live messages only.
- With `since=n`, the stream first replays stored messages with `id > n` and then switches to live. The hub subscribes before it takes the snapshot, so there are no gaps or duplicates.
- When the hub shuts down, it sends a `Close` frame.
- The Cateye client (`HubClient::subscribe(.., reconnect=true)`) reconnects with exponential backoff (0.5s → 10s) and resumes from the last seen id.

## Cateye output

The agent posts **Fog Reports** to `#cateye-summary` (configurable) as author `cateye`, using the same
`POST` endpoint. The agent ignores messages from that channel and from its own author, which prevents
feedback loops. See [design.md](design.md#66-publish-fog-report-形式) for the report format.

## Example (curl)

```bash
TOKEN=...; HUB=http://127.0.0.1:7878
curl -s -X POST "$HUB/api/channels/sre/messages" \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"author":"bob","text":"disk full on db-primary-01"}'
curl -s "$HUB/api/messages?since=0&limit=10" -H "Authorization: Bearer $TOKEN"
```
