// Main thread only. Input is a NUL-terminated UTF-8 event or "" to poll.
// The returned UTF-8 form is borrowed until the next call. NULL means unchanged.
const char * _Nullable labelkit_event(const char * _Nonnull input);
