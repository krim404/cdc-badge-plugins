# llm_chat

Chat with any OpenAI-compatible chat completions endpoint (OpenAI, Ollama,
LM Studio, vLLM, llama.cpp server, OpenRouter, ...). Questions are typed by
T9, answers show as a running chat on the canvas. Every request carries the
chat history.

## Setup

Chat list **3** opens Settings:

| Setting | Notes |
|---|---|
| Endpoint | Base URL up to the API version, e.g. `https://api.openai.com/v1` or `http://192.168.1.10:11434/v1` (Ollama). The plugin calls `<endpoint>/chat/completions` and `<endpoint>/models`. |
| API key | Stored in secure memory (rmem slot `llm_key`), shown only as set or `-`. Empty input removes it. Without a key no `Authorization` header is sent. Paste a long key over serial with `PASTE <key>` while the input is open. |
| Model | Loads the server's model list (first 100, sorted, the current model first); "Manual entry" or a failed list asks for the name. |
| System prompt | Sent as the first message of every request. A fresh install starts with a short prompt for brief answers in the language of the question, plain text or simple Markdown. Empty: none. |
| Max tokens | `max_tokens` of the request, default 512. 0 leaves it out (needed for OpenAI reasoning models, which reject `max_tokens`). |
| Temperature | Slider 0 leaves it out (server default), 1 to 21 set 0.0 to 2.0 (8 = 0.7). |
| Reset all | Erases settings, API key and all chats, then returns to the empty chat list. |

## Use

- Chat list: **Y** on "+ New chat" starts a chat and asks for the first
  question, **Y** on a chat opens it, **3** deletes a chat or opens Settings.
- Chat: **Y** asks, **2/8** scroll by a page, **N** back, **3** menu:
  - Show answer: the answer at the bottom of the screen in the Markdown viewer.
  - Regenerate: drops the last answer and sends the question again. Also
    resends a question whose request failed.
  - Edit last question: replaces the last question (and its answer) and sends it.
  - Clear chat: removes all messages, the chat stays in the list.
- The first question names the chat. `<think>` blocks of reasoning models are
  removed from answers.

## Command line

Settings, API key and chats are also reachable with
`PLUGIN CMD llm_chat <command>` over USB serial or BLE: `config`, `set`,
`key`, `list`, `show`, `ask`, `clear`, `delete` (see `AGENT.md`).

## Limits

- No streaming. The firmware stops a request after 60 s in total, so a slow
  model with a long answer times out; lower Max tokens then.
- T9 input holds at most 320 bytes per question.
- At most 12 chats. Each chat file is kept below 32 KiB by dropping its oldest
  messages; the kept part is what gets sent as history.
- Chats are JSON files (`c<id>.json`) in the plugin's vFAT folder and are
  readable over USB mass storage. The API key is not stored there.
- A key sent to a plain `http://` endpoint travels in clear text.
