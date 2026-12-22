# KanatAI, Kiko and Snow (1.1.0, Windows)

- `src/ai/core.rs`: Anthropic, OpenAI-compatible and Gemini requests, streaming,
  fallback. A model is left alone after 429/quota/auth/5xx errors; nothing is
  retried once an answer has started or after a timeout (double billing).
- `src/ai/mod.rs`, `panel.html`: side panel, chats (`ai-chats.json`), providers
  and models (`ai.json`), keys (DPAPI files), page text only on request.
- `src/ai/kiko.js`: the companion. It walks in the free part of the tab strip
  and in the panel; a child window cannot float over web pages without hiding
  them, so it does not walk over sites.
- `src/snow.rs`: a click-through layered window.

Not done: Android (panel, Kiko, snow), blur of the page behind the panel (the
panel sits beside the page), a test with a real paid API.
