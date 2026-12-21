# LLM Chat plugin: command line

The `llm_chat` plugin chats with an OpenAI-compatible endpoint. Its settings and chats can be read and changed over the badge command line, without opening the plugin.

## Reaching the badge

- USB serial, or BLE with `tools/ble_serial.py` from the firmware repository.
- Authenticate first with `AUTH <pin>`; the session is per transport.
- A command line holds at most 255 bytes, `PLUGIN CMD llm_chat ` included, so a question or system prompt has about 230 bytes.

Send `PLUGIN CMD llm_chat <command>`. The badge starts the plugin headless if needed and unloads it afterwards. Reply lines start with `| `, followed by exactly one status line: `OK` or `ERR handler <code>`. On failure the last reply line is `LC ERR <reason>`.

## Commands

| Command | Effect |
|---|---|
| `config` | Show the settings. |
| `set endpoint <url>` | Base URL up to the API version, e.g. `https://api.openai.com/v1`. `-` clears it. |
| `set model <name>` | Model name. `-` clears it. |
| `set system <text>` | System prompt, the rest of the line. `-` clears it. A fresh install starts with a short default prompt (`SYSTEM_DEFAULT` in `src/config.rs`). |
| `set max_tokens <n>` | 0 to 4096; `default` or `-` leaves it to the server. |
| `set temp <t>` | 0 to 2, one decimal; `default` or `-` leaves it to the server. |
| `key <api-key>` | Store the API key in secure memory. `key -` removes it. |
| `list` | List the chats, most recently used first. |
| `show <id> [offset]` | Print a chat, one page per call. |
| `ask <id\|new> <text>` | Send a question in chat `<id>` or a new chat and print the answer. Takes up to 60 s. |
| `clear <id>` | Remove all messages of a chat; the chat stays. |
| `delete <id>` | Delete a chat. |

Changing commands reply `LC OK`. The key travels in clear text on the command line and may show in a serial log.

```
PLUGIN CMD llm_chat set endpoint http://192.168.1.10:11434/v1
PLUGIN CMD llm_chat set model llama3.2
PLUGIN CMD llm_chat ask new What is the capital of France?
PLUGIN CMD llm_chat show 1
```

## Reply formats

`config`:

```
LC endpoint <url or ->
LC model <name or ->
LC system <text or ->
LC max_tokens <n or default>
LC temp <t or default>
LC key <set or ->
```

`list`: `LC <id> <title or ->` per chat, then `LC END <count>`.

`show`: `LC <msg> <user|ai> <text>` per text line, `<msg>` counting from 0. Lines longer than 180 bytes continue on the next reply line with the same prefix. A page holds at most 4096 bytes and ends with `LC MORE <next offset>` (call `show <id> <next offset>`) or `LC END <total lines>`.

`ask`: `LC ID <id>` (the chat, also for `new`), `LC CUT` when the answer stopped at `max_tokens`, then the answer in the `show` format from its first line, with the same `LC MORE`/`LC END` closing. A failed request keeps the question in the chat and replies `LC ERR <reason> (chat <id>)`.

## Errors

`unknown command`, `bad arguments`, `out of range`, `endpoint must be an http:// or https:// url`, `key too long`, `not configured` (endpoint or model missing), `chats full` (12 chats, delete one), `no such chat`, `chat unreadable`, `save failed`, `storage error <code>`, and for `ask`: `timeout`, `network error`, `api key rejected`, `http <status>[: <server text>]`, `bad answer`, `empty answer`, `answer cut off by max_tokens`.

A chat open on the badge screen shows changes from `ask`, `clear` and `delete` right away; the chat list updates when it is opened again.
