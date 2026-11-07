-- Closes the notification banners and alerts on the Tart VM's screen (scripts/vm.sh), so none
-- sits over a test window. Closing one renumbers the rest, so each pass starts over until a
-- pass finds none.
tell application "System Events" to tell process "NotificationCenter"
  repeat 10 times
    set found to false
    repeat with i from 1 to count of windows
      set elements to entire contents of window i
      repeat with e in elements
        try
          if subrole of e is "AXNotificationCenterAlert" then
            set found to true
            repeat with a in (actions of e)
              -- "Close" on macOS 26, "Clear" before.
              if (name of a) contains "Close" or (name of a) contains "Clear" then perform a
            end repeat
          end if
        end try
      end repeat
    end repeat
    if not found then exit repeat
    delay 0.3
  end repeat
end tell
