# Homepage recordings

Drop `.mp4` files (H.264) here with these exact names. Each one appears on the
homepage as soon as it exists; a missing one shows a placeholder naming the file.

| File | Shown for |
|------|-----------|
| `overview.mp4` | Intro section (below the install command) |
| `editing-highlighting.mp4` | Text editing: tree-sitter highlighting and folding |
| `editing-lsp.mp4` | Text editing: language servers |
| `editing-palette.mp4` | Text editing: command palette, pickers |
| `editing-themes.mp4` | Text editing: themes |
| `notebook-images.mp4` | Notebooks: inline plots and images |
| `notebook-lsp.mp4` | Notebooks: completions and diagnostics in cells |
| `notebook-tracebacks.mp4` | Notebooks: jump from a traceback |
| `notebook-export.mp4` | Notebooks: Quarto export |
| `table-transforms.mp4` | Tables: sort, filter, group, summaries |
| `table-plots.mp4` | Tables: plots |
| `table-sql.mp4` | Tables: SQL scratch buffer |
| `table-databases.mp4` | Tables: DuckDB/SQLite files, kernel dataframes |

The first bullet's recording in each section is shown as a still until a bullet
is clicked. Record every clip at the same terminal size (16:10 fits the frame
best) and keep each one short; GitHub rejects files over 100 MB.

To convert a screen recording (e.g. `.mov` or `.webm`):

    ffmpeg -i input.mov -c:v libx264 -crf 28 -preset slow -pix_fmt yuv420p -an -movflags +faststart output.mp4
