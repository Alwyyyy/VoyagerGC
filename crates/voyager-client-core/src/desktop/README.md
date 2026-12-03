# Desktop player archive

The PC User player is parked. Keep the Windows host and the Android app as the
published products. The GitHub release workflow and the Windows installer omit
the desktop player.

The desktop source remains available for local work. Build it explicitly with:

    cargo build --release -p voyager-client-core --features desktop-player --bin voyager-gc-client

The shared network client and the Android JNI library still build with the
default features.
