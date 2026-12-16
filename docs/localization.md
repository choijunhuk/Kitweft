# Interface languages

Kitweft starts in English unless the saved language preference or OS locale selects Korean, Japanese or Simplified Chinese. The Language control cycles through the four languages. Traditional Chinese locales fall back to English until a dedicated translation exists.

Static toolbar, tool and action buttons use the centralized `button(name)` path and `locale::tr`. Unknown text keeps the English source string. The localization regression test scans static `button("…")` calls in desktop Rust files and requires a centralized entry for every label. It also checks representative tool and confirmation labels in all three translated languages.

Dynamic status messages, user-provided names and some longer panel explanations remain in English. They need separate localization work because they are constructed at runtime. No user data is sent to an external translation service.
