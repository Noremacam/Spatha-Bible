#!/usr/bin/env python3
"""Generate src/i18n_catalog.rs from the translations in po/*.po.

    build-aux/generate_i18n.py           regenerate the catalog
    build-aux/generate_i18n.py --check   verify instead of writing

To add or change a translation, edit the .po files and rerun this script.
--check fails when the catalog is stale, when a string used in the UI has no
translation in some language, or when a translation's placeholders do not match.
"""

import ast
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / "src" / "i18n_catalog.rs"
LANGUAGES = (ROOT / "po" / "LINGUAS").read_text().split()
RUST_STRING = r'"((?:[^"\\]|\\.)*)"'


def parse_po(path):
    """Return {key: msgstr}, where key is msgid or "msgctxt\\x04msgid"."""
    entries = {}
    fields, current = {}, None

    def flush():
        if fields.get("msgid"):
            key = fields["msgid"]
            if "msgctxt" in fields:
                key = f"{fields['msgctxt']}\x04{key}"
            if key in entries:
                sys.exit(f"{path}: duplicate entry {key!r}")
            entries[key] = fields.get("msgstr", "")
        fields.clear()

    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.match(r'(msgctxt|msgid|msgstr) (".*")$', line)
        if match:
            keyword, text = match[1], ast.literal_eval(match[2])
            if keyword == "msgctxt" or (keyword == "msgid" and "msgid" in fields):
                flush()
            fields[keyword], current = text, keyword
        elif line.startswith('"'):
            fields[current] += ast.literal_eval(line)
        elif line.strip() and not line.startswith("#"):
            sys.exit(f"{path}: unsupported line: {line}")
    flush()
    return entries


def rust_literal(text):
    escapes = {"\\": "\\\\", '"': '\\"', "\n": "\\n", "\x04": "\\u{4}"}
    return '"' + "".join(escapes.get(c, c) for c in text) + '"'


def rust_unescape(text):
    text = re.sub(r"\\\n\s*", "", text)
    text = re.sub(r"\\u\{([0-9a-fA-F]+)\}", lambda m: chr(int(m[1], 16)), text)
    return text.replace("\\n", "\n").replace('\\"', '"').replace("\\\\", "\\")


def render(catalogs):
    out = [
        f"// Auto-generated translation catalog for {len(LANGUAGES)} languages (plus English).",
        "// Do not edit manually; edit po/*.po and rerun build-aux/generate_i18n.py.",
        "",
        "pub const SUPPORTED_LANGUAGES: &[&str] = &[",
        *(f'    "{lang}",' for lang in ["en", *LANGUAGES]),
        "];",
        "",
        "/// Looks up `msgid` (or `\"context\\u{4}msgid\"`) in the catalog for `lang`.",
        "pub fn lookup_catalog(lang: &str, msgid: &str) -> Option<&'static str> {",
        "    match lang {",
    ]
    for lang in LANGUAGES:
        out.append(f'        "{lang}" => match msgid {{')
        for key, text in catalogs[lang].items():
            if text:
                out.append(f"            {rust_literal(key)} => Some({rust_literal(text)}),")
        out += ["            _ => None,", "        },"]
    out += ["        _ => None,", "    }", "}", ""]
    return "\n".join(out)


def used_strings():
    """Return {msgid: file} for literals passed to tr()/tr_fmt() and translatable .ui text."""
    used = {}
    for path in sorted((ROOT / "src").rglob("*.rs")):
        if path.name in ("i18n_catalog.rs",):
            continue
        source = path.read_text(encoding="utf-8").split("#[cfg(test)]\nmod ")[0]
        for match in re.finditer(r"\btr(?:_fmt)?\(\s*" + RUST_STRING, source):
            used.setdefault(rust_unescape(match[1]), path)
        for match in re.finditer(r"\btr_for_lang\(\s*lang,\s*" + RUST_STRING, source):
            used.setdefault(rust_unescape(match[1]), path)
    for path in sorted((ROOT / "data" / "resources" / "ui").glob("*.ui")):
        for element in ET.parse(path).iter():
            if element.get("translatable") == "yes" and element.text:
                used.setdefault(element.text, path)
    return used


def placeholders(text):
    """Placeholders of `text` in a comparable form: `{}` and `{1}` both name argument 1."""
    found, position = [], 0
    for name in re.findall(r"\{(\w*)\}", text):
        if not name:
            position += 1
            name = str(position)
        found.append(name)
    return sorted(found)


def check(catalogs):
    problems = []
    used = used_strings()
    reference = catalogs[LANGUAGES[0]].keys()
    for lang in LANGUAGES:
        entries = catalogs[lang]
        for key, path in used.items():
            if not entries.get(key):
                problems.append(f"{lang}: missing {key!r} ({path.relative_to(ROOT)})")
        for key in reference ^ entries.keys():
            problems.append(f"{lang}: differs from {LANGUAGES[0]} in {key!r}")
        for key, text in entries.items():
            if placeholders(key) != placeholders(text):
                problems.append(f"{lang}: placeholders differ: {key!r} -> {text!r}")
    if CATALOG.read_text(encoding="utf-8") != render(catalogs):
        problems.append("src/i18n_catalog.rs is stale; run build-aux/generate_i18n.py")
    return problems


def main():
    catalogs = {lang: parse_po(ROOT / "po" / f"{lang}.po") for lang in LANGUAGES}
    if "--check" in sys.argv[1:]:
        problems = check(catalogs)
        print("\n".join(problems) or "Translations are complete and up to date.")
        sys.exit(1 if problems else 0)
    CATALOG.write_text(render(catalogs), encoding="utf-8")
    print(f"Wrote {CATALOG.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
