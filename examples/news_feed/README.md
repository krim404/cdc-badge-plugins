# news_feed (example)

Headline reader for any Atom or RSS feed. Default feed is
[Golem.de](https://rss.golem.de/rss.php?feed=ATOM1.0); the URL is stored
in NVS and editable on the badge.

## What it does

- On enter: GET the configured feed (at most 64 KiB are read), extract
  the first 10 entries, show their titles as a scrollable list. The five
  predefined XML entities (`&lt;` `&gt;` `&amp;` `&quot;` `&apos;`) are
  decoded, control characters are dropped.
- Y on a headline: show the full title and the summary in an info view
  (handy when the list view truncates long titles).
- Menu key on the list: a menu with **Reload** (fetch the feed again) and
  **Feed URL**, a T9 editor **pre-filled with the current URL**.
  Confirming saves the new URL to NVS and re-fetches; an empty input
  leaves the stored value untouched.

## Capabilities used

```json
"capabilities": {
  "wifi":           true,
  "http":           true,
  "nvs_namespace":  "plg_news_feed"
}
```

`prerequisites.wifi_connected` makes the host bring WiFi up before
`plugin_on_enter`.

Build and install: see [Getting Started](../../docs/getting_started.md).

Open **Plugins -> News Feed** on the badge.
