# The vcpkg triplet the managed edition's DuckDB builds its C libraries with
# (GDAL, PROJ, GEOS, curl, OpenSSL and the rest the extensions need).
#
# vcpkg's own arm64-osx builds each library twice, release and debug, and for the
# macOS version of the machine building it. This builds release only, which is
# all the library links, and for macOS 11, the oldest macOS DuckDB's own release
# library and shell run on, so no C library in the app needs a newer macOS than
# DuckDB does.
set(VCPKG_TARGET_ARCHITECTURE arm64)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE static)
set(VCPKG_CMAKE_SYSTEM_NAME Darwin)
set(VCPKG_OSX_ARCHITECTURES arm64)
set(VCPKG_OSX_DEPLOYMENT_TARGET 11.0)
set(VCPKG_BUILD_TYPE release)

# GEOS (LGPL-2.1, used by spatial and GDAL) and libmariadb (LGPL-2.1-or-later,
# used by mysql_scanner) are built as their own shared libraries so they ship
# beside DuckDB's in the app's Contents/Frameworks rather than inside it, and
# can be replaced on their own as the LGPL asks. Every other library here is
# under a permissive licence and stays static.
if(PORT STREQUAL "geos" OR PORT STREQUAL "libmariadb")
  set(VCPKG_LIBRARY_LINKAGE dynamic)
endif()
