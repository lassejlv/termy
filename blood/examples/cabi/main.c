/* Built against libcabi.so by run.sh. */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

#include "example.h"

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%d: %s (%s)\n", __LINE__, #c, ex_last_error()); return 1; } } while (0)

static void on_wake(void *data) { ++*(int *)data; }
static void *other_thread(void *t) { return (void *)(uintptr_t)(ex_term_feed(t, (const uint8_t *)"zz", 2) || ex_last_error()[0]); }

int main(void) {
  ex_term_t *t = ex_term_new(4);
  int wakes = 0;
  ex_row_t row;
  CHECK(t && !ex_term_new(0));
  CHECK(ex_term_set_wake(t, on_wake, &wakes) == 0);
  CHECK(ex_term_feed(t, (const uint8_t *)"abc", 3) == 0 && wakes == 1);
  CHECK(ex_term_feed(t, NULL, 3) == 1 && ex_term_feed(NULL, NULL, 0) == 1);
  CHECK(ex_term_feed(t, (const uint8_t *)"abcde", 5) == 2 && !strcmp(ex_last_error(), "too long: 5 bytes"));
  CHECK(ex_term_row(t, 0, &row) == 0 && row.len == 4 && row.cells[2] == 'c' && row.cols == 4 && !row.wrapped);
  CHECK(ex_term_row(t, 1, &row) == 4 && ex_term_row(t, 0, NULL) == 1);
  CHECK(ex_term_set_title(t, "caf\xc3\xa9") == 0 && ex_term_set_title(t, "\xff") == 2 && ex_term_set_title(t, NULL) == 1);
  pthread_t th;
  void *failed;
  CHECK(!pthread_create(&th, NULL, other_thread, t) && !pthread_join(th, &failed) && !failed && wakes == 2);
  /* A bug ends the process, as panic=abort does. */
  pid_t pid = fork();
  if (pid == 0) { fclose(stderr); ex_term_bug(t); _exit(0); }
  int status = 0;
  waitpid(pid, &status, 0);
  CHECK(!WIFEXITED(status) || WEXITSTATUS(status) != 0);
  ex_term_free(t);
  puts("cabi: ok");
  return 0;
}
