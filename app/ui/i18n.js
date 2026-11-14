// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
// UI translation. Catalogs come from the Rust side (locales/*.json), with
// English as base and fallback for missing keys.
"use strict";

const I18n = {
  locale: "en",
  available: ["en"],
  catalog: {},

  t(key, args) {
    let s = Object.prototype.hasOwnProperty.call(this.catalog, key) ? this.catalog[key] : key;
    for (const [k, v] of Object.entries(args || {})) {
      s = s.split(`{${k}}`).join(String(v));
    }
    return s;
  },

  async load(locale) {
    const { invoke } = window.__TAURI__.core;
    this.catalog = await invoke("catalog", { locale });
    this.locale = locale;
    document.documentElement.lang = locale;
    this.apply(document);
  },

  apply(root) {
    root.querySelectorAll("[data-i18n]").forEach((el) => {
      el.textContent = this.t(el.dataset.i18n);
    });
    root.querySelectorAll("[data-i18n-placeholder]").forEach((el) => {
      el.placeholder = this.t(el.dataset.i18nPlaceholder);
    });
  },
};
