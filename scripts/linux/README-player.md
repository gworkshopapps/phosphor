# Phosphor on Linux

**Preview**, for Intel and AMD computers (x86_64) and for the Raspberry Pi 5 and other 64-bit ARM boards (arm64). It needs
glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Raspberry Pi OS Bookworm, or later) and a graphics driver with Vulkan.

On Ubuntu, Debian and Raspberry Pi OS the `.deb` file is easier than this folder: it installs what's needed by itself.
`sudo apt install ./Phosphor-linux-x86_64.deb` (or `./Phosphor-linux-arm64.deb`)

## Run it from this folder

1. Unpack: `tar xzf Phosphor-linux-*.tar.gz`
2. Make sure these are installed (a system with a desktop has most of them).
   Ubuntu 24.04, Debian 13 and later:
   ```
   sudo apt install libasound2t64 libudev1 libusb-1.0-0 libvulkan1 mesa-vulkan-drivers libegl1 libxkbcommon0 \
     libxkbcommon-x11-0 libx11-6 libx11-xcb1 libxcursor1 libxi6 libxrandr2 curl
   ```
   Ubuntu 22.04 and Debian 12: the same with `libasound2` instead of `libasound2t64`.
   If Save and Import open no file window, install `zenity` too.
3. Start: `Phosphor/Phosphor.sh`

FFmpeg comes in the `lib` folder next to the program.

## Use it as a player

It is the whole app. A common use is a player that follows a Phosphor on another computer and shows its outputs in sync.

1. Session panel › **Follow another Phosphor**: type the other computer's address, click **Follow**, then tick
   **Every time Phosphor starts (a player)**. It then plays that computer's show (project, beat, clips) on its own
   outputs and mapping.
2. **Media:** the movies and pictures must be on this computer **at the same paths** (copy them, or use a shared drive
   mounted at the same place).

## Not on Linux yet

Capturing a screen or window, NDI, video tracking and Remove Background. Syphon is only on the Mac, Spout only on Windows.
