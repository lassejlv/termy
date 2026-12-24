#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
typedef struct ex_term ex_term_t;
typedef struct { const uint64_t *cells; size_t len; uint16_t cols; bool wrapped; } ex_row_t;
const char *ex_last_error(void);
ex_term_t *ex_term_new(uint16_t cols);
void ex_term_free(ex_term_t *t);
uint32_t ex_term_feed(ex_term_t *t, const uint8_t *bytes, size_t len);
uint32_t ex_term_set_title(ex_term_t *t, const char *title);
uint32_t ex_term_row(const ex_term_t *t, uint16_t y, ex_row_t *out);
uint32_t ex_term_set_wake(ex_term_t *t, void (*wake)(void *), void *data);
uint32_t ex_term_bug(ex_term_t *t);
