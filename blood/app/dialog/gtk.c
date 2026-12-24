/* GTK 3's message dialog, loaded at run time (libgtk-3.so.0, no link-time dependency) and run on
 * one thread of its own (termy-gtk), which GTK requires of every call. In C because GTK's calls
 * take a variable number of arguments. */
#define _GNU_SOURCE
#include <stdint.h>

#ifdef __linux__
#include <dlfcn.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <string.h>

enum { GTK_DIALOG_MODAL = 1, GTK_BUTTONS_NONE = 0, FIELDS = 5, MAX_BUTTONS = 16 };

typedef void Widget;

/* The GTK calls a message dialog needs. */
static struct {
    int (*init_check)(int *, char ***);
    Widget *(*message_dialog_new)(Widget *, int, int, int, const char *, ...);
    void (*format_secondary_text)(Widget *, const char *, ...);
    Widget *(*add_button)(Widget *, const char *, int);
    void (*set_default_response)(Widget *, int);
    void (*set_title)(Widget *, const char *);
    void (*set_keep_above)(Widget *, int);
    int (*run)(Widget *);
    void (*destroy)(Widget *);
    void *(*style_context)(Widget *);
    void (*add_class)(void *, const char *);
    int (*events_pending)(void);
    int (*main_iteration)(void);
} gtk;

static bool load(void) {
    void *lib = dlopen("libgtk-3.so.0", RTLD_NOW);
    if (!lib) return false;
#define SYM(field, name) \
    if (!(gtk.field = (__typeof__(gtk.field))dlsym(lib, name))) return false
    SYM(init_check, "gtk_init_check");
    SYM(message_dialog_new, "gtk_message_dialog_new");
    SYM(format_secondary_text, "gtk_message_dialog_format_secondary_text");
    SYM(add_button, "gtk_dialog_add_button");
    SYM(set_default_response, "gtk_dialog_set_default_response");
    SYM(set_title, "gtk_window_set_title");
    SYM(set_keep_above, "gtk_window_set_keep_above");
    SYM(run, "gtk_dialog_run");
    SYM(destroy, "gtk_widget_destroy");
    SYM(style_context, "gtk_widget_get_style_context");
    SYM(add_class, "gtk_style_context_add_class");
    SYM(events_pending, "gtk_events_pending");
    SYM(main_iteration, "gtk_main_iteration");
#undef SYM
    return true;
}

/* A dialog for the GTK thread, and its answer. It lives in the caller's frame, who waits. */
typedef struct Job {
    struct Job *next;
    const char *strings;
    uint64_t len;
    uint64_t answer;
    bool done;
} Job;

static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static Job *first, *last;
static bool started;

/* The strings are the message's kind and default button as digits, the title, the message, the
 * detail, then a button each: 'd' for a destructive one or '-', and its label. */
static uint64_t show(const char *strings, uint64_t len) {
    const char *s[FIELDS + MAX_BUTTONS];
    int n = 0;
    for (const char *at = strings, *end = strings + len; at < end && n < FIELDS + MAX_BUTTONS; at += strlen(at) + 1) s[n++] = at;
    int buttons = n - FIELDS;
    if (buttons < 1) return 0;
    Widget *d = gtk.message_dialog_new(NULL, GTK_DIALOG_MODAL, s[0][0] - '0', GTK_BUTTONS_NONE, "%s", s[3]);
    if (!d) return 0;
    if (s[4][0]) gtk.format_secondary_text(d, "%s", s[4]);
    gtk.set_title(d, s[2]);
    gtk.set_keep_above(d, 1);
    int chosen = 0;
    for (const char *c = s[1]; *c; c++) chosen = chosen * 10 + (*c - '0');
    for (int i = 0; i < buttons; i++) {
        Widget *button = gtk.add_button(d, s[FIELDS + i] + 1, i);
        if (s[FIELDS + i][0] == 'd' && button) gtk.add_class(gtk.style_context(button), "destructive-action");
    }
    gtk.set_default_response(d, chosen);
    int response = gtk.run(d);
    gtk.destroy(d);
    while (gtk.events_pending()) gtk.main_iteration();
    return response >= 0 && response < buttons ? (uint64_t)response + 2 : 1;
}

static void *serve(void *arg) {
    (void)arg;
    pthread_setname_np(pthread_self(), "termy-gtk");
    bool ok = load() && gtk.init_check(NULL, NULL);
    pthread_mutex_lock(&mu);
    for (;;) {
        while (!first) pthread_cond_wait(&changed, &mu);
        Job *job = first;
        first = job->next;
        if (!first) last = NULL;
        pthread_mutex_unlock(&mu);
        uint64_t answer = ok ? show(job->strings, job->len) : 0;
        pthread_mutex_lock(&mu);
        job->answer = answer;
        job->done = true;
        pthread_cond_broadcast(&changed);
    }
    return NULL;
}

/* Shows a dialog on the GTK thread, which starts with the first one, and waits: 0 when GTK can't
 * show it, 1 when it was closed, else the clicked button's place and 2. */
uint64_t termy_app_gtk_dialog(const uint8_t *strings, uint64_t len) {
    if (!strings || len == 0 || strings[len - 1] != 0) return 0;
    Job job = { .strings = (const char *)strings, .len = len };
    pthread_mutex_lock(&mu);
    if (!started) {
        pthread_t thread;
        sigset_t all, had;
        sigfillset(&all);
        pthread_sigmask(SIG_SETMASK, &all, &had);
        started = pthread_create(&thread, NULL, serve, NULL) == 0;
        pthread_sigmask(SIG_SETMASK, &had, NULL);
        if (started) pthread_detach(thread);
    }
    if (started) {
        if (last) last->next = &job;
        else first = &job;
        last = &job;
        pthread_cond_broadcast(&changed);
        while (!job.done) pthread_cond_wait(&changed, &mu);
    }
    pthread_mutex_unlock(&mu);
    return job.answer;
}
#else
uint64_t termy_app_gtk_dialog(const uint8_t *strings, uint64_t len) {
    (void)strings;
    (void)len;
    return 0;
}
#endif
