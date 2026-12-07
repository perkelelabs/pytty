# The titles of the menu bar share one menu

Status: accepted.

GNOME Shell 46 (Ubuntu 24.04) accepts a new grabbing popup only with the serial of a key
or a click that came after the last change of the keyboard focus, and the close of the old
menu changes the focus. With `GtkPopoverMenuBar`, each title has its own popover, so each
move to the next menu is a new popup: after a key, a move of the pointer onto another
title could not open its menu, and the code that waited for a refused menu depended on GTK
internals that GTK 4.24 changed. The Linux menu bar (`apps/linux/src/ui/menu_bar.rs`)
therefore draws its titles itself and has one `GtkPopoverMenu` for all of them. A move to
the next menu (a key, a motion of the pointer) changes the content and the place of the
open menu (`xdg_popup.reposition`), and opens no new popup, so no compositor can refuse
it.

## Considered Options

- **Keep `GtkPopoverMenuBar` and wait for a refused menu** (2026-12, before this ADR): the
  title stayed highlighted and the next key or click opened it. The pointer after a key
  could not open a menu on GNOME 46. With GTK 4.24, crossing events that GTK makes up at a
  grab change go through the `leave` handler of the bar, which clears its active item, and
  then Right and Left reach only File and Help.
- **Open the next menu as a child of the old one before the old one closes**: Mutter 46
  checks the serial for each grabbing popup, also for a nested one
  (`meta_wayland_xdg_popup` setup: `meta_wayland_seat_can_popup`), so it refuses it in the
  same way.
- **Send the serial of the last click**: GDK sends the newest serial of a key or a click
  (`_gdk_wayland_seat_get_last_implicit_grab_serial`), and an application cannot choose
  it.

## Consequences

- GTK closes the open menu at a press outside it, also on the bar. The window opens a menu
  again when the pointer is on the bar after such a close (`MenuBar::reopen_at`): the menu
  of the title there, else the menu that was open. On GNOME 46 this works while the button
  is down; a click that ends before kukka opens the menu again (a script, a very fast tap)
  closes the bar.
- The keys Left and Right, the motion of the pointer and the clicks on titles are kukka's
  code, not GTK's.
- A change of the content does not make GTK forget an open submenu (seen with GTK
  4.24), and the next key then uses the freed submenu. Kukka closes the submenus first,
  with the Left move of GTK (`Menus::close_submenus`).
- The submenus (Edit > Find) are still popovers of their own: a submenu that opens on
  hover after a key can still be refused on GNOME 46.
