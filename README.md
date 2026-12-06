# crossreverse

A CrossOver-style Windows app runner for macOS, built on upstream Wine.

crossreverse adopts the *architecture* of CodeWeavers' CrossOver: bottles,
templates, a single launcher, per-bottle graphics back ends, upgrade on
launch. It contains no CodeWeavers code, art or data. Licensing and DRM are
out of scope.

* [docs/crossover-architecture.md](docs/crossover-architecture.md): how CrossOver 26.3 is put together, with the evidence for each claim
* [docs/gap-analysis.md](docs/gap-analysis.md): what crossreverse has and what it still needs
* [docs/adoption-plan.md](docs/adoption-plan.md): the phased plan (phase 1 is done)

## Layout

```
crates/crossreverse-core   library: config, bottles, store, runtimes, graphics, lock, templates, launcher
crates/crossreverse-cli    `crossreverse` binary
scripts/smoke-gptk.sh      live test against a real Wine runtime
```

| CrossOver | crossreverse |
|---|---|
| `bin/wine` Perl launcher | `Launcher::prepare` / `execute` |
| `cxbottle --create --template` | `crossreverse bottle create --template` |
| `cxbottle.conf` | `bottle.conf` (`[Bottle]`, `[EnvironmentVariables]`, `[DllOverrides]`, `[BackendFiles]`) |
| `~/Library/Application Support/CrossOver/Bottles`, `default` symlink, `system.reg` marker | `~/Library/Application Support/crossreverse/Bottles`, same conventions |
| `CX_GRAPHICS_BACKEND` + patched `cxcompatdb.so` | `CR_GRAPHICS_BACKEND`, resolved by the launcher into DLL links + overrides |
| `[Bottle] Timestamp` vs `BuildTimestamp` → template `setup --upgrade` | `RuntimeStamp` vs runtime stamp → `wineboot -u` |
| one bundled Wine | pluggable runtimes (GPTK, Wine Stable/Devel/Staging, any build) |

## Quick start

```bash
cargo build --release
```

```bash
target/release/crossreverse runtime list
```

```bash
target/release/crossreverse bottle create Games --template win10_64 --dll "mscoree,mshtml="
```

```bash
target/release/crossreverse run --bottle Games "C:\\Program Files\\App\\app.exe"
```

The first bottle you create becomes the default, so `--bottle` can be left
out after that. Other useful commands:

* `crossreverse bottle list | info | rename | delete --yes | default NAME`
* `crossreverse bottle set NAME graphics dxvk|dxmt|d3dmetal|wined3d|auto`
* `crossreverse bottle set NAME sync msync|esync|none`
* `crossreverse bottle env-var NAME KEY=VALUE`
* `crossreverse bottle dll NAME d3d11=n,b`
* `crossreverse component add dxvk ~/Downloads/dxvk-macOS` (DXVK/DXMT release folders)
* `crossreverse start file.docx`, `crossreverse shell`, `crossreverse quit [--wait]`
* `crossreverse env` and `crossreverse run --dry-run …` show exactly what would run

Graphics back ends: `auto` uses the runtime's built-in layer (D3DMetal on
GPTK, wined3d elsewhere). DXVK needs `winevulkan` in the runtime; DXMT needs
`winemetal.so` installed into the runtime. If a back end can't be used, the
launcher warns and falls back, as CrossOver does.

`bottle delete` moves the bottle to the Trash rather than deleting it.

## Tests

```bash
cargo test
```

```bash
scripts/smoke-gptk.sh
```

`cargo test` runs the unit tests plus end-to-end CLI tests against a fake
Wine. The smoke script creates a real bottle with Apple's Game Porting
Toolkit Wine in a temporary data directory.
