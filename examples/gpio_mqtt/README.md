# gpio_mqtt

Example plugin that polls the Grove, SAO and header GPIO lines (Grove 2/3, SAO 15/16, header 4, 5,
6, 7, 9, 14, 40) as digital inputs and publishes the initial state plus changes to an MQTT broker.

Settings are opened with `[3]` from the canvas view:

- MQTT server URL, for example `mqtt://broker.local:1883` (stored in plugin NVS)
- optional username (stored in plugin NVS)
- optional password, stored in the secure element (rmem slot `mqtt_pass`). The input always opens
  empty and an empty input keeps the stored password; "Clear password" removes it. A toast reports
  whether the change was stored.
- topic (stored in plugin NVS)

This example uses MQTT 3.1.1 QoS 0 over the generic TCP socket host API. There is no TLS
(`mqtts://`): username, password and every message travel unencrypted, which the status line shows.
Subscriptions are out of scope.

Each badge connects with its own client id, `cdcbadge` followed by its WiFi MAC in hex, so several
badges can share a broker. Socket operations wait at most 500 ms. After a failed connection attempt
the next one follows after 5 s, and the gap doubles up to 60 s. Every 30 s without traffic the plugin
sends a PINGREQ; when the broker closed the session or left the previous PINGREQ unanswered, the
plugin connects again.
