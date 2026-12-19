# Workbench design baseline

`prototype-r3.html` is the approved r3 offline preview (2026-12-19). Its SHA-256 is `1d53b76cdfb305f73d410eb815e460ae2340fc86304200fb72cba42fed2947b3`. The privacy review found no private paths, process markers, personal data or credentials to redact. The copy is byte-for-byte unchanged. Runtime and model data are simulated.

From the repository root, regenerate after an approved prototype change, then check for drift:

```sh
node apps/workbench/scripts/derive-design-fixture.mjs
node apps/workbench/scripts/derive-design-fixture.mjs --check
```

Never edit `design-fixture.json` directly. The script reads the HTML as text, preserving CSS values and stripping the `--` prefix from token names. `shared` contains typography and geometry; `themes` contains matching light and dark palettes. Components are literal element IDs, not generated row IDs. Profiles, capabilities and states use the preview's identifiers. Review the extraction patterns if the preview's declaration syntax changes.

`--check` does not write files. It compares the complete serialized fixture, including the source digest, and reports the first differing line. Use the regenerated fixture to update `DESIGN.md` and `DESIGN.dark.md`, not the other way around.
