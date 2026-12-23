# Getting started

sakharov is a terminal text editor with Helix-style modal editing, Jupyter
notebooks and a data table view. This page gets you from install to a working
setup; the [command reference](commands.md) covers every command and key.

## Install

sakharov is built from source and installs a single binary called `sv`. You
need a [Rust toolchain](https://rustup.rs) (`cargo` and `rustc`).

With cargo:

```bash
cargo install --git https://github.com/christian-johnson/sakharov
```

Or from a clone, which installs to `~/.local/bin/sv`:

```bash
git clone https://github.com/christian-johnson/sakharov.git
cd sakharov
./install.sh
```

Optional extras:

- **A terminal with the Kitty graphics protocol** (Kitty, Ghostty or WezTerm)
  to see plots and images in notebooks and the table view. Other terminals
  work, just without images.
- **Language servers** for the languages you use, e.g. `pylsp` and `ruff` for
  Python, `rust-analyzer` for Rust, `typescript-language-server` for
  JavaScript/TypeScript.
- **[Quarto](https://quarto.org)** if you want to export notebooks to PDF or HTML.

To uninstall, run `./uninstall.sh` from the clone (or
`cargo uninstall sakharov`), and delete `~/.config/sakharov` if you no longer
want your settings.

## Opening files

```bash
sv notes.md            # open a file
sv +42 src/main.rs     # open at line 42
sv analysis.ipynb      # notebooks open in the notebook view
sv sales.parquet       # data files open as a table
sv                     # start with an empty buffer
```

Run `sv` from your project root: it uses the launch directory as the
workspace for language servers, and looks for a Python virtual environment
from there.

## Editing basics

sakharov is modal and selection-first, in the style of
[Helix](https://helix-editor.com): you select text first, then choose what to
do with it.

| Key | What it does |
|-----|--------------|
| `h` `j` `k` `l` | Move left, down, up, right |
| `w` `b` `e` | Next word, previous word, end of word |
| `x` | Select the current line |
| `v` | Select mode: motions extend the selection |
| `mi` / `mo` | Select inside / around a text object, e.g. `mi(` |
| `d` / `c` / `y` | Delete / change / yank the selection |
| `p` / `P` | Paste after / before |
| `u` / `U` | Undo / redo |
| `i` / `a` | Insert before / after the cursor; `Esc` returns to Normal mode |
| `/` / `?` | Search forward / backward |
| `Space` | Command palette: fuzzy search over every command |
| `:` | Command line, e.g. `:w`, `:q`, `:theme` |
| `g` | Goto mode; a popup lists what follows |

When you don't know a key, press `Space` and search for the command by name;
the palette shows each command's key binding next to it.

## Notebooks

Open any `.ipynb` file. Cells are edited in place with the ordinary editing
keys; the notebook adds a few of its own:

| Key | What it does |
|-----|--------------|
| `]` / `[` | Next / previous cell |
| `Ctrl+E` | Run the focused cell (also `Shift+Enter` on terminals that report it) |
| `J` / `K` | Scroll half a page through the whole notebook |
| `go` | Open the focused cell full-screen |
| `zO` | Expand a long output |

Adding, deleting and converting cells, restarting the kernel and running all
cells are in the command palette (`Space`).

Code runs in a Python process started from the nearest virtual environment
(`.venv`, `venv`, `.env` or `env`, searched upward from the notebook). The
kernel starts the first time you run a cell. Matplotlib figures and images
display inline when your terminal supports Kitty graphics.

See [Notebooks](commands.md#notebooks) in the command reference for the full
list.

## Tables and SQL

`.csv`, `.tsv`, `.parquet`, `.jsonl`, `.ndjson` and `.arrow` files open as a
grid. Parquet and the other binary formats are read through DuckDB a window
of rows at a time, so large files open quickly.

| Key | What it does |
|-----|--------------|
| `S` | Summary statistics for the cursor column |
| `F` | Value counts for the cursor column |
| `gs` / `gf` / `gr` | Sort / filter / group by the cursor column |
| `u` | Undo the last sort, filter or group |
| `p` | Plot the cursor column |
| `/` | Search the grid |
| `Enter` | Read the full text of a cell |

`:sql` opens a scratch buffer for queries. `Ctrl+E` runs the statement under
the cursor and opens the result as a grid:

```sql
SELECT region, sum(amount) FROM 'sales.csv' GROUP BY region
```

`:attach analytics.duckdb` makes a local DuckDB or SQLite file available
(always read-only) and `gt` browses its tables. From a notebook, `gv` lists
the kernel's variables and opens any dataframe as a grid. sakharov never
handles database credentials: connect to remote databases in a notebook cell
and view the result with `gv`.

More in [Tabular data](commands.md#tabular-data-csvtsv) and
[SQL and other data formats](commands.md#sql-and-other-data-formats).

## Configuration

Settings live in `~/.config/sakharov/config.toml`. Anything you set there is
merged over the
[defaults](https://github.com/christian-johnson/sakharov/blob/main/config/default.toml),
which double as documentation for every option. `:config-reload` applies
changes without restarting.

```toml
[theme]
name = "tokyonight"

[editor]
tab_width = 4
relative_line_numbers = true

[keys.normal]
"ctrl+t" = "open-command-palette"
```

`:theme` opens a picker that previews each theme as you move through the
list. See [Themes](themes.md) for the built-in list and how to write your own.

## Language servers

Language servers are configured per language. For Python, a common setup uses
`pylsp` for completions and navigation, with `ruff` for formatting and code
actions:

```toml
[language_servers.python]
command = "pylsp"

[[language_servers.python.extra_servers]]
command = "ruff"
args = ["server"]
features = ["format", "code-actions", "diagnostics"]

[language_servers.rust]
command = "rust-analyzer"

[language_servers.javascript]
command = "typescript-language-server"
args = ["--stdio"]
```

The Python server only starts when a virtual environment is found, so imports
resolve against your project rather than the system Python. If something
isn't working, `:lsp-doctor` reports what each server is doing.
