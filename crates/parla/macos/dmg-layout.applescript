-- Lays out the Parla .dmg window in Finder (the AppIconPackaging board): a
-- 560 x 300 icon view with no toolbar or status bar, the background drawn by
-- dmg-background.js, the app on the left and the Applications link on the
-- right. Finder saves the layout to the volume's .DS_Store.
--   osascript dmg-layout.applescript <volume name>
-- The positions must match ICON_Y, APP_X and APPS_X in dmg-background.js.
on run argv
	set volumeName to item 1 of argv
	tell application "Finder"
		tell disk volumeName
			open
			set current view of container window to icon view
			set toolbar visible of container window to false
			set statusbar visible of container window to false
			-- 560 x 300 of content under the title bar.
			set the bounds of container window to {200, 120, 760, 448}
			set viewOptions to the icon view options of container window
			set arrangement of viewOptions to not arranged
			set icon size of viewOptions to 104
			set text size of viewOptions to 13
			set background picture of viewOptions to file ".background:background.tiff"
			set position of item "Parla.app" of container window to {140, 130}
			set position of item "Applications" of container window to {420, 130}
			close
			open
			update without registering applications
			delay 2
			close
		end tell
	end tell
end run
