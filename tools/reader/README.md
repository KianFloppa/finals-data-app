# The text reader

`src/scanner/reader.rs` reads the scoreboard for the lobby ranks, the same on Windows and Linux. The two small networks in
`assets/reader.bin` (0.25 MB) were trained by us, on the processor of a normal PC, only with made-up pictures:

- free fonts from Fontsource (`npm pack @fontsource/<name>`), never the game's own files
- made-up scoreboards and lines of text, with player names from Embark's public ranked boards (`names.json`, not in this repo)

Steps (Python 3, `torch numpy pillow`; the paths at the top of `gen.py` say where the fonts and background pictures are):

1. `make.py l <seed>` and `make.py s <seed>`: lines and whole scoreboards into `d/`
2. `train_read.py <rounds>`: the letters. `train_find.py <rounds>`: where text is
3. `export.py`: `reader.bin`, then copy it to `assets/`

Check with `BENCH=<folder> cargo test --release bench_reader -- --ignored --nocapture`: whole screens `b0.ppm`, `b1.ppm` ...
and `truth.json` with the Embark IDs in each. On our 8 test screens with 96 players it reads 96 (2026-12-26); tesseract read 88.
`board.pgm` is a cut of one of them, for the normal tests.

`titles.pgm` / `titles.txt`: the top left corner of 18 real scoreboards (1280 x 720, no names) and the board each one means, for the tests in `title.rs`.
The check before every release is `bench_all` (src/scanner/README.md).
