### Changed

- Dropping or opening a folder with two or more top-level data files (not counting `.json` files) now opens the Add sources list on that folder's own files first, whether or not any of them join, and loads only the ticked files.
  Every top-level data file starts ticked except `.json` files, which appear unticked so you can include them explicitly; folders with one readable data file skip the list, and both the full and Mac App Store editions behave alike.
