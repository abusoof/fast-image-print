# Security

People print identity cards, contracts and certificates with Fast Image Print. These are
the rules it follows.

- **No network.** The program has no code that connects to the internet: no uploads, no
  statistics, no update check, no account.
- **Your photos are never changed.** Edits apply to the printed page or to new files.
- **Little is kept.** Only your language, way of editing, view size and print options are
  saved, in `%APPDATA%\FastImagePrint\settings.json`. Photos and their names are not.

Printers and Windows itself may keep copies of what is printed. That is outside of this
program.

## Reporting a problem

Please do not open a public issue for a vulnerability. Use **Report a vulnerability** in
the *Security* tab of this repository.
