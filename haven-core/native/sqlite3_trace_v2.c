/* -DSQLITE_OMIT_TRACE compiles SQLite's tracer out (Security Rule 15), and with
 * it this symbol, which MDK's store still calls through rusqlite at every close
 * to clear a tracer that cannot exist; rusqlite discards the result. Linked
 * whole, so a build that loses the flag fails on the duplicate definition
 * instead of shipping the tracer (tracker T-SQLITE-TRACE-STUB). */
int sqlite3_trace_v2(void *db, unsigned mask,
                     int (*callback)(unsigned, void *, void *, void *), void *ctx) {
  (void)db;
  (void)mask;
  (void)callback;
  (void)ctx;
  return 0;
}
