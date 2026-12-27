Explorust 1.0: a file manager in the style of the Windows 11 File Explorer, written in Rust.

- Search in the open folder and everything below it, or on all drives from "This PC"
- Copy, cut, paste and drag & drop together with other Windows programs
- Preview, icon views, Quick access, selection rectangle
- Encrypted file transfer to another PC in the same network, protected by a six-digit code

The program is the same as 0.1.1. Compared with 0.1.0, the search now includes subfolders and
all drives, and results show their folder.

**Download `explorust.exe` and start it.** No installer and no extra files needed. For Windows, 64-bit.
To update, replace the old file.

Good to know:

- The program is not signed, so Windows SmartScreen may warn when you start it for the first time.
- The first time you receive files, Windows asks about the firewall. Private networks are enough.
- The transfer has been tested between two windows on one PC, not yet between two PCs.
- The search looks at names, not file contents, and stops at 5000 results.

Explorust is not a Microsoft product.
