# Phosphor on Linux

**Preview.** Two downloads: `Phosphor-linux-x86_64.tar.gz` for ordinary Intel / AMD PCs, and
`Phosphor-linux-arm64.tar.gz` for the Raspberry Pi 5 and other 64-bit ARM boards. Both need glibc 2.36 or newer
(Raspberry Pi OS Bookworm, Debian 12, Ubuntu 24.04) and a graphics driver with Vulkan. Both are the whole app; a common
use is a **player** that follows a Phosphor on a Mac over the network and shows its outputs in sync.

## Run it

1. Unpack: `tar xzf Phosphor-linux-*.tar.gz`
2. Make sure these are installed (a system with a desktop has most of them):
   `sudo apt install libxkbcommon-x11-0 libasound2 libvulkan1 mesa-vulkan-drivers`
3. Start: `Phosphor/Phosphor.sh`.
4. To play a Mac's show: Session panel › **Follow another Phosphor**, type the Mac's address, **Follow**, then tick
   **Every time Phosphor starts (a player)**. The Pi then plays the Mac's show (project, beat, clips) on its own
   outputs and mapping.
5. **Media:** the Mac's movies and pictures must be on the Pi **at the same paths** (copy them, or use a shared
   drive mounted at the same place).

The Raspberry Pi 5's GPU runs Phosphor through Vulkan. FFmpeg comes in the `lib` folder next to the program.
Not available on Linux: Syphon, NDI, Spout, screen capture, Apple-only video tracking.
