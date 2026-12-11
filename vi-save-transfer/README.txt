VI Save Transfer 1.2.0
======================

Moves game saves between your decrypted PS5 saves (GarlicTransfer) and the
CNF LARP launcher. Open VI Save Transfer directly. Settings are kept in %APPDATA%\VI Save Transfer.

NEW IN 1.2.0
  - Save times are the time the game saved each save (from the save
    itself, not when the file was extracted), shown in this PC's time zone.
    Options > Save times switches between 12-hour (10:55 PM, the default)
    and 24-hour (22:55) time.
  - Click SAVED IN GAME (or its arrow) to sort newest first (the default)
    or oldest first.
  - A converted save keeps the time it was saved in game, so the newest
    save still shows as the newest after converting.

NEW IN 1.1.0
  - LARP to PS5 now writes the save archive the way the game itself stores a save
    (encrypted and signed, flags 0x180), the same as your decrypted PS5
    saves. GarlicSaves needs this to encrypt the folder; 1.0.0's plain
    save archive caused download failures.
  - Slots the game saved itself under LARP (stored with the game's
    encryption) can now be converted too; nothing is greyed out any more.
  - The save metadata keeps the exact layout GarlicSaves gave the template save,
    and the save's slot number and SAVEDATA_LIST_PARAM are set to match.

FIRST RUN: OPTIONS
  CNF launcher save folder    the folder holding the launcher’s save slots
                              (choosing the CNF folder itself works: the slots are found inside it)
  Decrypted PS5 saves folder  the folder holding your decrypted PS5 save folders
  PS5 to LARP output          straight into the CNF save folder (default), or a folder you choose
  LARP to PS5 output          where the PS5 save folders are written

PS5 TO LARP
  Lists every decrypted PS5 save. Tick one or more, press Convert. Each gets
  its own SARC number: its PS5 number if that slot is free, otherwise the
  lowest free one (the list shows which). Existing slots are never
  overwritten. Load them in game under Pause > Load Game, with
  $env:LARP_PATCH = "0x28d0d60=31c0c3:ffc9f7c1" in launch.ps1 as before.

LARP TO PS5
  Lists the LARP slots. Converted slots are written as decrypted PS5 save
  folders with the save data, archive, metadata, and system files in the
  layout GarlicTransfer expects, so it can encrypt and
  upload them: open the folder in GarlicTransfer, Save & encrypt, then
  Upload to PS5 with your own account as the target. Numbers already used by
  your decrypted PS5 saves and the output folder are skipped. One of your
  decrypted PS5 saves is used as the template for sce_sys (param.sfo,
  keystone, icon).

  If GarlicTransfer says free submissions are closed (HTTP 429), that is
  GarlicSaves' queue being full, not the save: try again later.

Each page has "Open output folder" next to Convert, and the Activity log at
the bottom lists every conversion (Copy puts it on the clipboard).

Windows may warn about an unknown publisher the first time (the program is
not signed): More info > Run anyway.

CREDITS
  The game's save encryption (AES key, counter and integrity trailer) was
  worked out and published by alfizari. This program
  uses those published values in its own code.
