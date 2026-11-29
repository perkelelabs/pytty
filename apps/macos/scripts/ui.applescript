-- Reads and presses the controls of the Kukka Settings window through System Events (Accessibility).
-- AXPress and AXConfirm do not take the keyboard focus. For the checks in the VM (docs/macos.md,
-- "GUI runs in the VM"): SwiftUI controls are not NSControls, so the debug steps of the app cannot
-- reach them, and a SwiftUI button has no name in the accessibility tree, so a control is chosen
-- by its place among the controls of its role, counted from 0 in the order of the window.
--   osascript ui.applescript dump                    one line for each control: role, index, value, placeholder, help
--   osascript ui.applescript press <button index>    AXPress
--   osascript ui.applescript type <field index> <text>   set a text field and confirm it (Return)
--   osascript ui.applescript items <popup index>      the items of a pop-up button, separated by commas
--   osascript ui.applescript set <field index> <text>    set a text field without confirming it
--   osascript ui.applescript pick <popup index> <item>   choose an item of a pop-up button
--   osascript ui.applescript toggle <switch index>   AXPress of a switch
-- The window is the one with a toolbar; a sheet on it is searched instead when there is one.
on run argv
	set verb to item 1 of argv
	tell application "System Events" to tell process "Kukka"
		set theWindow to missing value
		repeat with w in windows
			if (count of toolbars of w) > 0 then
				set theWindow to w
				exit repeat
			end if
		end repeat
		if theWindow is missing value then error "no Settings window"
		set root to theWindow
		if (count of sheets of theWindow) > 0 then set root to sheet 1 of theWindow
		set everything to entire contents of root
		set nb to 0
		set nt to 0
		set np to 0
		set nc to 0
		set out to ""
		repeat with e in everything
			set r to role of e
			set idx to -1
			if r is "AXButton" then
				set idx to nb
				set nb to idx + 1
			else if r is "AXTextField" then
				set idx to nt
				set nt to idx + 1
			else if r is "AXPopUpButton" then
				set idx to np
				set np to idx + 1
			else if r is "AXCheckBox" then
				set idx to nc
				set nc to idx + 1
			else if r is "AXStaticText" then
				set out to out & "text | " & my attr(e, "AXValue") & linefeed
			end if
			if idx >= 0 then
				if verb is "dump" then
					set out to out & r & " | " & idx & " | " & my attr(e, "AXValue") & " | " & my attr(e, "AXPlaceholderValue") & " | enabled " & my attr(e, "AXEnabled") & linefeed
				else if idx is (item 2 of argv) as integer and my wanted(verb, r) then
					if verb is "press" or verb is "toggle" then
						perform action "AXPress" of e
					else if verb is "type" then
						set value of attribute "AXFocused" of e to true
						set value of e to item 3 of argv
						perform action "AXConfirm" of e
					else if verb is "set" then
						set value of attribute "AXFocused" of e to true
						set value of e to item 3 of argv
					else if verb is "items" then
						perform action "AXPress" of e
						delay 0.5
						set names to name of every menu item of menu 1 of e
						try
							perform action "AXCancel" of menu 1 of e
						end try
						set AppleScript's text item delimiters to ", "
						set joined to names as text
						set AppleScript's text item delimiters to ""
						return joined
					else if verb is "pick" then
						perform action "AXPress" of e
						delay 0.4
						click menu item (item 3 of argv) of menu 1 of e
					end if
					return "ok"
				end if
			end if
		end repeat
		if verb is "dump" then return out
	end tell
	error "no control " & verb & " " & (item 2 of argv)
end run

on wanted(verb, r)
	if verb is "press" then return r is "AXButton"
	if verb is "toggle" then return r is "AXCheckBox"
	if verb is "type" or verb is "set" then return r is "AXTextField"
	return r is "AXPopUpButton"
end wanted

on attr(e, name)
	tell application "System Events"
		try
			set v to value of attribute name of e
			if v is missing value then return ""
			return v as text
		end try
	end tell
	return ""
end attr
