/* np_types.h: the part of wcpui/npop.h that the link's logic (core.c, npanel.h) needs without hmi's
 * positions: the pop-up kinds and the request. MUST stay identical to npop.h's (build.sh compares the struct text and
 * the enums and stops on a difference). os_hmi.c includes npop.h itself and never this file. */
#ifndef NP_TYPES_H
#define NP_TYPES_H
enum { NP_CONFIRM, NP_THREE, NP_PROGRESS, NP_LOAD, NP_NKIND };
enum { NP_PARK_X = -2000, NP_LINE_H = 40, NP_SPIN_MS = 83, NP_BTN_CH = 40, NP_LINE_CH = 128 };

/* what the panel wants shown (the worker fills one; np_want copies it) */
struct np_req {
    int kind;                       /* NP_*; -1 nothing */
    int nlines;                     /* 1..6 */
    char line[6][NP_LINE_CH];       /* UTF-8 */
    char btn[3][NP_BTN_CH];         /* UTF-8; the template's button count */
    int spin;                       /* NP_PROGRESS: 1 turning; NP_LOAD: 1 the spinner (line[0] "" = no banner) */
    int who;                        /* the caller's name for what this shows (a press counts only for it) */
    int inert[3];                   /* 1: a busy button ("Turning off…"): no glow, no click, no press */
    int top;                        /* > 0: the frame's top at this y (over our Phones list: under
                                     * its title bar), instead of the middle; 0 = the middle */
};
enum { NP_WHO_ITEM = 16 };      /* who >= this: one of the add-on's own pop-ups (not a view the user opened) */
#define NP_ITEM(w) ((w) >= NP_WHO_ITEM)
#endif
