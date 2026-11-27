# Schema diet release validation

- Built commit: `d9673178`
- Executable: `target/release/qidi.exe`
- SHA256: `87d97705033f1a8f784c916aa896884dd6a339ad9b7c3e2bdd7988457e027d9d`
- Method: isolated `QIDI_HOME` + local mock OpenAI-compatible server; real headless executable request captured.
- Old executable: `6eb94ae8`, schema 10595 tokens, 33 tools.
- New executable: `d9673178`, schema 8601 tokens, 33 tools.
- Delta: -1994 tokens (-18.8%).
- System prompt: 961 tokens, SHA256 identical across old/new.
- E1 decision: not rerun; this change is schema-description-only, structural signature/default/golden are unchanged, and the real executable probe confirms identical tool set and system prompt.
