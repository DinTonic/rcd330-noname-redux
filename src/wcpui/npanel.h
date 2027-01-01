/* npanel.h: the panel's pop-up views (panel.h) as native pop-ups (npop.h); the same texts and actions as the
 * drawn pop-ups in full.c (paint_popup, pn_tap). The phone list stays drawn. Nothing here has run on the car.
 * Also the add-on's own pop-ups (panel.h pn_item): "not found", the Bluetooth-busy banner, the spinner. */
#ifndef NPANEL_H
#define NPANEL_H

/* about the characters one pop-up line shows (561 px text box, ~14.5 px a character) */
enum { NP_FIT_CH = 38 };

/* a long text over up to n lines of about w characters (cut at spaces); returns the lines used */
static int pn_np_wrap(const char *t, char (*out)[NP_LINE_CH], int n, int w)
{
    int k = 0;
    while (*t == ' ') t++;
    while (*t && k < n) {
        int len = (int)strlen(t), cut = len;
        if (len > w && k < n - 1) {
            cut = w;
            while (cut > w / 2 && t[cut] != ' ') cut--;
            if (t[cut] != ' ') { cut = w; while (cut > 1 && ((unsigned char)t[cut] & 0xc0) == 0x80) cut--; }   /* whole UTF-8 characters */
        }
        snprintf(out[k++], NP_LINE_CH, "%.*s", cut, t);
        t += cut;
        while (*t == ' ') t++;
    }
    return k;
}

/* the request for the open view; 0 = this view stays drawn (or nothing open) */
static int pn_native_req(const struct pn *p, const struct pn_ui *u, const struct pn_sys *s, const char *version,
                         struct np_req *r)
{
    memset(r, 0, sizeof *r);
    r->kind = -1;
    switch (p->view) {
    case PV_FORGET:
        r->kind = NP_CONFIRM; r->nlines = 3;
        snprintf(r->line[0], NP_LINE_CH, "Forget %s?", p->forget_name);
        snprintf(r->line[1], NP_LINE_CH, "It will no longer connect wirelessly");
        snprintf(r->line[2], NP_LINE_CH, "until it is added again.");
        snprintf(r->btn[0], NP_BTN_CH, "Cancel");
        snprintf(r->btn[1], NP_BTN_CH, "Forget");
        return 1;
    case PV_WIRELESS: {
        int on = pn_wl_shown(p, s);
        const char *pend = pn_wl_text(p);
        const char *name = u->there && u->state == ST_CONNECTED ? pn_who(u) : "none";
        const char *wifi = s->pending ? "From the next start" : s->wifi[0] ? s->wifi :
                           s->wireless && s->adapter && s->start == PS_FAILED ? "Could not start" :
                           s->wireless && s->adapter && (s->start == PS_ADAPTER || s->start == PS_STARTING) ? "Starting\xe2\x80\xa6" : "Off";
        r->kind = p->settings ? NP_THREE : NP_CONFIRM; r->nlines = 6;   /* Close | Turn off / Turn on (no Restart);
                                                 * + Settings with the settings page on */
        if (pn_cable(s) && !pend)       /* a phone on the cable: wireless waits */
            snprintf(r->line[0], NP_LINE_CH, "%s", s->cable == 2 || s->hwcable == 2 ? "Android on cable \xc2\xb7 wireless paused" :
                     "iPhone on cable \xc2\xb7 wireless paused");
        else snprintf(r->line[0], NP_LINE_CH, "Wireless CarPlay: %s%s%s", on ? "On" : pn_paused(s) && !pend ? "Paused, tap Turn on" : "Off",
                      pend ? " \xc2\xb7 " : "", pend ? pend : "");   /* paused by Disconnect */
        snprintf(r->line[1], NP_LINE_CH, "Adapter: %s", s->adapter ? "Connected" : "Not plugged in");
        snprintf(r->line[2], NP_LINE_CH, "Wi-Fi: %s", wifi);
        snprintf(r->line[3], NP_LINE_CH, "iPhone: %s", name);
        snprintf(r->line[4], NP_LINE_CH, "Logs: %s%s", s->logs[0] && strcmp(s->logs, "off") ? "on the iPhone: " : "", s->logs[0] ? s->logs : "off");
        snprintf(r->line[5], NP_LINE_CH, "Version: %s", s->version[0] ? s->version : version);
        snprintf(r->btn[0], NP_BTN_CH, "Close");
        snprintf(r->btn[1], NP_BTN_CH, "%s", p->wlp == WLP_OFF ? "Turning off\xe2\x80\xa6" : p->wlp == WLP_ON ? "Turning on\xe2\x80\xa6" : on ? "Turn off" : "Turn on");
        r->inert[1] = p->wlp == WLP_OFF || p->wlp == WLP_ON;   /* busy label: no glow, no click */
        if (p->settings) snprintf(r->btn[2], NP_BTN_CH, "Settings");
        return 1;
    }
    case PV_SETRESET:       /* the settings page's Reset settings */
        r->kind = NP_CONFIRM; r->nlines = 2;
        snprintf(r->line[0], NP_LINE_CH, "Reset wireless CarPlay settings?");
        snprintf(r->line[1], NP_LINE_CH, "Phones and the Wi-Fi password stay.");
        snprintf(r->btn[0], NP_BTN_CH, "Cancel");
        snprintf(r->btn[1], NP_BTN_CH, "Reset");
        return 1;
    case PV_SETRESTART:     /* after the page's Back, a change of Car name / Keep connected / Wi-Fi channel / Reset */
        r->kind = NP_CONFIRM; r->nlines = 2;
        snprintf(r->line[0], NP_LINE_CH, "Wireless CarPlay restarts");
        snprintf(r->line[1], NP_LINE_CH, "to use the new settings.");
        snprintf(r->btn[0], NP_BTN_CH, "Later");
        snprintf(r->btn[1], NP_BTN_CH, "Restart now");
        return 1;
    case PV_ADD: {
        char t[16];
        r->kind = NP_PROGRESS; r->nlines = 6; r->spin = 1;
        snprintf(r->line[0], NP_LINE_CH, "Adding a phone: %s", pn_carname(s));   /* the longer name: shorter lines (cut at ~38 chars) */
        snprintf(r->line[1], NP_LINE_CH, "iPhone: Settings \xe2\x80\xba General \xe2\x80\xba CarPlay");
        snprintf(r->line[2], NP_LINE_CH, "Tap %s,", pn_carname(s));
        snprintf(r->line[3], NP_LINE_CH, "then Use CarPlay Wirelessly.");
        snprintf(r->line[4], NP_LINE_CH, "Closes by itself once it is added.");
        if (u->pair_left >= 0) { pn_mmss(u->pair_left, t, sizeof t); snprintf(r->line[5], NP_LINE_CH, "Visible for %s more", t); }
        else snprintf(r->line[5], NP_LINE_CH, "Getting ready\xe2\x80\xa6");
        snprintf(r->btn[0], NP_BTN_CH, "Cancel");
        return 1;
    }
    case PV_NOADD: {        /* off: Cancel | Turn on (2 buttons); else why, one Close (spinner parked) */
        int ab = pn_add_block(s);
        const char *line = 0, *title = 0, *body = 0;
        char b[160];
        pn_block_texts(ab, p, s, &line, &title, &body, b, sizeof b);
        r->kind = ab == AB_OFF ? NP_CONFIRM : NP_PROGRESS;
        r->spin = ab == AB_STARTING;    /* a wait: VW's template with its spinner turning */
        snprintf(r->line[0], NP_LINE_CH, "%s", title ? title : "");
        r->nlines = 1 + pn_np_wrap(body ? body : "", &r->line[1], 3, NP_FIT_CH);
        if (ab == AB_OFF) {
            snprintf(r->btn[0], NP_BTN_CH, "Cancel");
            snprintf(r->btn[1], NP_BTN_CH, "%s", p->wlp == WLP_ON ? "Turning on\xe2\x80\xa6" : "Turn on");
            r->inert[1] = p->wlp == WLP_ON;
        } else snprintf(r->btn[0], NP_BTN_CH, "Close");
        return 1;
    }
    }
    return 0;
}

/* a button released on the native pop-up of the open view: the same actions as pn_tap */
static enum pn_act pn_native(struct pn *p, int btn, const struct pn_ui *u, const struct pn_sys *s)
{
    (void)u;
    switch (p->view) {
    case PV_FORGET:
        if (btn == 0) { p->view = PV_LIST; return PA_REDRAW; }
        if (btn == 1) { p->view = PV_LIST; return PA_FORGET; }
        break;
    case PV_WIRELESS:
        if (btn == 0) { p->view = PV_NONE; return PA_REDRAW; }
        if (btn == 2 && p->settings) { p->view = PV_NONE; return PA_SETTINGS; }   /* closes, then the page opens */
        if (p->wlp) return PA_NONE;     /* a tap still on its way */
        if (btn == 1) return s->wireless ? PA_WL_OFF : PA_WL_ON;     /* no Restart button */
        break;
    case PV_SETRESET:
    case PV_SETRESTART: {
        int v = p->view;
        p->view = PV_NONE;
        if (btn == 1) return v == PV_SETRESET ? PA_SETRESET : PA_SETRESTART;
        return PA_SETCANCEL;
    }
    case PV_ADD:
        if (btn == 0) { p->view = PV_NONE; return PA_PAIR_CANCEL; }
        break;
    case PV_NOADD:
        if (btn == 0) { p->view = PV_LIST; return PA_REDRAW; }
        if (btn == 1 && pn_add_block(s) == AB_OFF) return p->wlp ? PA_NONE : PA_WL_ON;
        break;
    }
    return PA_NONE;
}
/* the request for the add-on's own pop-ups (pn_item's PI_* bits); 0 = nothing. who: NP_WHO_ITEM + the bits. */
static int pn_item_req(int item, int st, const struct pn_ui *u, struct np_req *r)
{
    memset(r, 0, sizeof *r);
    r->kind = -1;
    if (item & PI_NF) {         /* the stock 3-button pop-up; the page's own centre texts stay under it */
        r->kind = NP_THREE; r->nlines = 3; r->who = NP_WHO_ITEM + PI_NF;
        if (st == SC_RADIOFAIL) {
            snprintf(r->line[0], NP_LINE_CH, "CarPlay could not start on the radio.");
            if (u->retry > 0) snprintf(r->line[1], NP_LINE_CH, "Trying again in %d s.", u->retry);
            else snprintf(r->line[1], NP_LINE_CH, "Trying again by itself.");
            snprintf(r->line[2], NP_LINE_CH, "Tap Try again to start it now.");
        } else {
            snprintf(r->line[0], NP_LINE_CH, "%s did not answer.", pn_who(u));
            snprintf(r->line[1], NP_LINE_CH, "iPhone: are Bluetooth and Wi-Fi on?");
            snprintf(r->line[2], NP_LINE_CH, "%s", u->gaveup ? "Tap Try again to call it again." : "The radio keeps trying by itself.");   /* the safety net gave up */
        }
        snprintf(r->btn[0], NP_BTN_CH, "Close");
        snprintf(r->btn[1], NP_BTN_CH, "Choose phone");
        snprintf(r->btn[2], NP_BTN_CH, "Try again");
        return 1;
    }
    if (item & (PI_BAN | PI_SPIN)) {    /* the stock "loading" pop-up: no button, taps go through to the page */
        r->kind = NP_LOAD; r->nlines = 1; r->who = NP_WHO_ITEM + (item & (PI_BAN | PI_SPIN));
        r->spin = (item & PI_SPIN) != 0;
        if (item & PI_BAN) snprintf(r->line[0], NP_LINE_CH, "Radio Bluetooth busy: sound may crackle.");
        return 1;
    }
    return 0;
}
#endif
