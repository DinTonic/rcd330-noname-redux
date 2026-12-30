/*
 * wcp-multi: one static program for the small tools of the package (flash space).
 * As separate static musl programs each tool would carry its own ~40-50 KB copy of the C library; one
 * program for them saves about 100 KiB of flash. The tools' sources are unchanged (src/wcp-multi/build.sh builds
 * each with its main() renamed and its other symbols made local, so they cannot clash); this file only picks the tool
 * by the name the program was started under (argv[0], without its folder), as BusyBox does:
 *   rtk-btfw      src/rtk-btfw/rtk_btfw.c      the dongle's Bluetooth firmware loader (run.sh, $X/rtk-btfw)
 *   wcp-racecalm  src/wcp-racecalm/racecalm.c  the SD card watcher's wait (run.sh's watcher, a link in RAM)
 *   wcp-eject     src/wcp-eject/wcp_eject.c    the dongle's driver CD eject (run.sh, $X/wcp-eject)
 *   wcp-btloop    src/wcp-btloop/btloop.c      the radio's own Bluetooth re-init loop fix (run.sh's watcher, a link in RAM)
 *   anything else src/hmiprep/hmiprep.c              the native screen's start tool (launch.sh: /opt/wcpui/hmiprep go)
 * On flash it is /opt/wcp/ui/hmiprep (and its hard link /opt/wcpui/hmiprep), the path the launch.sh line has always run,
 * so that line and the install's Phones steps are unchanged; run.sh links the other names to it in its RAM disk
 * after checking it against the install manifest. hmiprep is the default so that every call that worked before
 * (any name of the file) still runs hmiprep.
 */
#include <string.h>

int hmiprep_main(int argc, char **argv);
int rtkbtfw_main(int argc, char **argv);
int racecalm_main(int argc, char **argv);
int eject_main(int argc, char **argv);
int btloop_main(int argc, char **argv);

int main(int argc, char **argv)
{
    const char *b = argc > 0 && argv[0] ? argv[0] : "";
    const char *s = strrchr(b, '/');
    if (s) b = s + 1;
    if (!strcmp(b, "rtk-btfw")) return rtkbtfw_main(argc, argv);
    if (!strcmp(b, "wcp-racecalm")) return racecalm_main(argc, argv);
    if (!strcmp(b, "wcp-eject")) return eject_main(argc, argv);
    if (!strcmp(b, "wcp-btloop")) return btloop_main(argc, argv);
    return hmiprep_main(argc, argv);
}
