# barim Help

barim is a lightweight text editor for macOS. It opens files of hundreds of megabytes instantly, types
Korean with the system input method, and works entirely offline.

*한국어 설명은 [README](../README.md)에 있습니다.*

## Basics

- **Open** files with File > Open (⌘O), by dragging them onto a window, or from the Finder
  (Open With > barim). Each file opens in a tab. File > Open Recent lists recent files.
- **Save** with ⌘S, Save As with ⇧⌘S. File > Revert to Saved discards unsaved changes.
- **Print** with ⌘P. Long lines wrap to the page; the header shows the file name and the footer
  shows page numbers. File > Page Setup (⇧⌘P) chooses the paper.
- **Encodings**: UTF-8 (with or without BOM), UTF-16, CP949 (EUC-KR), Shift_JIS, EUC-JP and Latin-1
  are detected when a file opens. Use File > Reopen with Encoding if the text looks wrong, and
  File > Save with Encoding to change it. The window subtitle shows the current encoding and line
  endings. File > Line Endings converts between LF and CRLF.
- **Syntax highlighting** for Rust, C/C++, JavaScript/TypeScript, Python, Go, Java, shell, JSON,
  TOML/INI, YAML and SQL, picked from the file extension.

## Keyboard shortcuts

| Action | Keys |
|---|---|
| Box (column) selection | ⌥-drag |
| Add or remove a cursor | ⌘-click |
| Add a cursor above / below | ⌥⌘↑ / ⌥⌘↓ |
| Also select the next occurrence | ⌘D |
| Keep only the main cursor | Esc |
| Find / next / previous / use selection | ⌘F / ⌘G / ⇧⌘G / ⌘E |
| Go to line (`line` or `line:column`) | ⌘L |
| Indent / outdent | ⌘] / ⌘[ (Tab / ⇧Tab with several lines selected) |
| Toggle line comment | ⌘/ |
| Duplicate line | ⇧⌘D |
| Move line up / down | ⌥↑ / ⌥↓ |
| Bigger / smaller / actual size text | ⌘+ / ⌘- / ⌘0 |
| Choose font (monospaced only) | ⌘T |
| Print / page setup | ⌘P / ⇧⌘P |

## Find and replace

Turn on **Regex** in the Find window to search with patterns such as `\d+`, `^\s*$` or `(\w+)=(\w+)`.
In the replacement use `$1` or `${name}` for groups, `\n` for a line break and `\t` for a tab.
`^` and `$` match at every line. `\w`, `\b` and case-insensitive matching cover ASCII letters only
(for Hangul use a range such as `[가-힣]`).

## View settings

The View menu sets the font and size, tab width (2, 4 or 8 columns), indentation (tabs or 2, 4 or 8
spaces), Show Whitespace (space `·`, tab `→`, full-width space `□`, line end `↵`) and Wrap Lines.
Settings apply to every window and are remembered. When a file opens, barim detects whether it is
indented with tabs or spaces; the status bar shows the indentation of the current document.
Edit > Auto Indent keeps the indentation of the previous line when you press Return.

## Safety

- If another program changes an open file, barim notices when you come back to the window. Without
  unsaved changes it reloads quietly; otherwise it asks which version to keep.
- Unsaved text is copied aside every few seconds. If barim quits unexpectedly, the text is restored
  in a tab the next time it starts.
- At quit, barim remembers the open windows, tabs and cursor positions and reopens them
  (File > Reopen Files at Launch turns this off).
- barim never connects to the network. See the [privacy policy](../PRIVACY.md).

## vi mode

Turn it on with Edit > vi Mode (remembered). The status bar shows the mode, pending keys and the
command line. Normal-mode keys are read by keyboard position, so they work with a Korean input
method switched on.

- Motions: `h j k l` `w b e ge W B E gE` `0 ^ $ g_` `f F t T ; ,` `gg G {n}G` `{ }` `%` `H M L`
  `Ctrl-d/u/f/b/e/y`
- Operators: `d c y > < ~ g~ gu gU` with motions and text objects (`iw aw iW aW i" a' i( a{ i[ a< ip ap`
  and so on), `dd cc yy`, counts (`3dw`, `d3w`)
- Other: `x X D C Y s S r J gJ p P u Ctrl-r .` `i a I A o O` `m{a-z}` `` `{a-z} '{a-z} ``
- Visual: `v V Ctrl-v`; in a block, `I A c` edit many lines at once
- Registers: `"a`–`"z` (uppercase appends), `"0`–`"9`, `"-`, `"_`, `"+`/`"*` (system clipboard)
- Search: `/ ? n N * #` (vim patterns: `\(\) \| \+ \= \{n,m} \< \>`, `\v`, `\c` `\C`)
- Substitute: `:s/pattern/text/[g i I n e]`, `:%s`, `:'<,'>s`, `:2,5s`, `:.,+3s`, repeat with `&` `:&&`;
  `\1` and `&` in the text, `\r` for a line break
- Commands: `:w :q :q! :wq :x :{line} :$ :u :red :noh`, `:set ic scs et sw=4 cb=unnamed` (remembered)

## Language

Menus and messages follow the system language: Korean or English, whichever comes first in your
preferred languages (English otherwise). To use another language for barim only, choose barim in
System Settings > General > Language & Region > Applications.

## Support

Report problems or ask questions at <https://github.com/psmng/barim/issues>.
