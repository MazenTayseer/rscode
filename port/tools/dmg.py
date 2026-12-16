"""Finder layout for dmgbuild. All positions are in points."""

import os

app = os.path.abspath(defines["app"])
files = [app]
symlinks = {"Applications": "/Applications"}
background = os.path.abspath("port/assets/dmg.png")
window_rect = ((160, 140), (640, 400))
icon_size = 104
text_size = 13
icon_locations = {os.path.basename(app): (162, 213), "Applications": (478, 213)}
