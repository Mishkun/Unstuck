# Inbox desktop tests

Keep the owner’s active app and key window unchanged. Start with headless tests and scenes. For a live check, use the isolated launcher and covered-window driver in [the native runtime guide](integrations/rune/RUNTIME.md). Use the same focus check for release rehearsals.

Do not raise or activate a test window, send global input, or drive the production bundle as a fixture. If a check needs the foreground, report it as untested on this Mac. Run physical drag and Quick Look tests in a dedicated macOS VM.
