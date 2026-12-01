import os
import json

from ...modules.Config.DashboardConfig import DashboardConfig
from ...modules.Security.Validation import resolve_under, validate_filename


class Locale:
    def __init__(self):
        self.localePath = os.path.realpath('./static/locale/')
        self.activeLanguages = {}
        active_langs_path = resolve_under(self.localePath, "active_languages.json")
        with open(active_langs_path, "r", encoding="utf-8") as f:
            self.activeLanguages = json.loads(f.read())

    def getLanguage(self) -> dict | None:
        currentLanguage = DashboardConfig.GetConfig("Server", "dashboard_language")[1]
        if currentLanguage == "en":
            return None
        lang_fname = f"{currentLanguage}.json"
        ok, err = validate_filename(lang_fname)
        if not ok:
            return None
        try:
            lang_path = resolve_under(self.localePath, lang_fname)
        except ValueError:
            return None
        if os.path.exists(lang_path):
            with open(lang_path, "r", encoding="utf-8") as f:
                return dict(json.loads(f.read()))
        else:
            return None

    def updateLanguage(self, lang_id):
        lang_fname = f"{lang_id}.json"
        ok, err = validate_filename(lang_fname)
        if not ok:
            DashboardConfig.SetConfig("Server", "dashboard_language", "en")
            return
        try:
            lang_path = resolve_under(self.localePath, lang_fname)
        except ValueError:
            DashboardConfig.SetConfig("Server", "dashboard_language", "en")
            return
        if not os.path.exists(lang_path):
            DashboardConfig.SetConfig("Server", "dashboard_language", "en")
        else:
            DashboardConfig.SetConfig("Server", "dashboard_language", lang_id)


AllLocale:Locale = Locale()