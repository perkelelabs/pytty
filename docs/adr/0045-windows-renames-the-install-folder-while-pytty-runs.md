# Windows renames the install folder while pytty runs

Status: accepted.

Windows cannot overwrite or delete a running exe or a loaded DLL, so an update needed a closed
pytty, and closing pytty ends the programs in its panes. But Windows can rename the folder that
holds these files. So `pytty-setup --replace-running` renames the whole install folder to a
backup and puts the new version in its place, and the old pytty continues with its files in the
backup.

## Decision

- Setup swaps the whole folder, as it does when pytty is closed. It does not change single files.
- Only the option does this. Without it, setup still stops with exit code 4 when pytty runs,
  because the exit codes are a contract with winget.
- Each backup has its own number and stays until no program uses a file in it. Setup and the start
  of pytty delete the free ones.
- When Windows refuses the rename, setup puts the old version back and tells the user what to
  close.

## Considered Options

- Close pytty first (`--close-running`, the behaviour until now): an install from a pane of pytty
  would end itself, and each update ends the programs of the user at a time that the user did not
  select.
- Rename file by file: this also works while a shell has its working directory in the folder. But
  a stop in the middle leaves files of two versions, and Windows then gives the path of the backup
  for the old process, so setup must search there too.
- One folder for each version and a small program that starts the newest one: no rename is
  necessary. But it changes the shortcut, the PATH, the taskbar pins and the uninstaller, and
  there is one more program to sign and to keep.

## Consequences

- The rename fails when a program has the install folder as its working directory or has a file in
  it open. pytty leaves the folder at its start for this reason.
- An old pytty uses the new files that it opens by the install path: `OpenConsole.exe` for a new
  pane, and the files of the web page. A new version must thus work with the `conpty.dll` of the
  old one.
- Windows gives the install path for an old process. Setup cannot tell an old pytty from a new one
  by its path.
- Two or more old versions can use disk space at the same time, about 70 MB each.
