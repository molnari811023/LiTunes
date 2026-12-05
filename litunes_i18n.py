#!/usr/bin/env python3
"""
LiTunes i18n - gettext (.po/.mo) + Qt6 System Translations Helper

Provides unified localization for both CLI/core (`gettext`) and PyQt6 GUI
(`gettext` for LiTunes strings + `qt6-translations` for native Qt dialogs).

Supported languages:
  - `en` (English, default fallback)
  - `de` (Deutsch)
  - `hu` (Magyar)
"""

from __future__ import annotations

import gettext
import os
from pathlib import Path
from typing import Any

REPO_DIR = Path(__file__).resolve().parent
LOCALE_DIR = REPO_DIR / "locale"
DOMAIN = "litunes"
SUPPORTED_LANGUAGES = ("en", "de", "hu")

_current_lang = "en"
_translation: gettext.NullTranslations = gettext.NullTranslations()
_qt_translators: list[Any] = []


def detect_system_lang() -> str:
    """Detect preferred supported language from `LITUNES_LANG`, `LC_ALL`, or `LANG`."""
    for var in ("LITUNES_LANG", "LC_ALL", "LC_MESSAGES", "LANG"):
        val = os.environ.get(var, "").strip()
        if not val:
            continue
        code = val.split(".")[0].split("_")[0].lower()
        if code in SUPPORTED_LANGUAGES:
            return code
    return "en"


def set_language(lang: str | None = None) -> str:
    """Activate gettext translation for `lang` (auto-detects if None). Returns active code."""
    global _current_lang, _translation
    chosen = (lang or detect_system_lang()).split(".")[0].split("_")[0].lower()
    if chosen not in SUPPORTED_LANGUAGES:
        chosen = "en"
    _current_lang = chosen
    _translation = gettext.translation(
        DOMAIN,
        localedir=str(LOCALE_DIR),
        languages=[chosen, "en"],
        fallback=True,
    )
    return _current_lang


def get_language() -> str:
    """Return currently active language code (`en`, `de`, or `hu`)."""
    return _current_lang


def _(message: str) -> str:
    """Translate a singular UI/CLI string using the active gettext catalog."""
    return _translation.gettext(message)


def ngettext(singular: str, plural: str, n: int) -> str:
    """Translate a pluralized UI/CLI string using the active gettext catalog."""
    return _translation.ngettext(singular, plural, n)


def install_qt_translations(app: Any, lang: str | None = None) -> list[str]:
    """Load Qt6 system translations (`qtbase_<lang>`, `qt_<lang>`) onto a QApplication."""
    from PyQt6.QtCore import QLibraryInfo, QTranslator

    chosen = (lang or _current_lang).split(".")[0].split("_")[0].lower()
    # Remove previously installed Qt translators when switching language live
    for old in _qt_translators:
        app.removeTranslator(old)
    _qt_translators.clear()

    if chosen == "en":
        return []

    trans_dir = QLibraryInfo.path(QLibraryInfo.LibraryPath.TranslationsPath)
    loaded: list[str] = []
    for prefix in ("qtbase", "qt"):
        tr = QTranslator(app)
        if tr.load(f"{prefix}_{chosen}", trans_dir):
            app.installTranslator(tr)
            _qt_translators.append(tr)
            loaded.append(f"{prefix}_{chosen}")
    return loaded


# Initialize with system locale on import
set_language()
