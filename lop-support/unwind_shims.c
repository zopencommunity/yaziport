/* z/OS: no unwinder; stubs for the _Unwind_* family (backtrace crate).
 * Stack traces report location only, like the gitui port. */
typedef void *_Unwind_Context;
typedef unsigned long _Unwind_Word;

_Unwind_Word _Unwind_GetCFA(_Unwind_Context ctx) { (void)ctx; return 0; }
_Unwind_Word _Unwind_GetIP(_Unwind_Context ctx) { (void)ctx; return 0; }
_Unwind_Word _Unwind_GetIPInfo(_Unwind_Context ctx, int *ip_before_insn) { (void)ctx; *ip_before_insn = 0; return 0; }
_Unwind_Word _Unwind_GetGR(_Unwind_Context ctx, int index) { (void)ctx; (void)index; return 0; }
_Unwind_Word _Unwind_GetRegionStart(_Unwind_Context ctx) { (void)ctx; return 0; }
_Unwind_Word _Unwind_GetLanguageSpecificData(_Unwind_Context ctx) { (void)ctx; return 0; }
_Unwind_Word _Unwind_GetTextRelBase(_Unwind_Context ctx) { (void)ctx; return 0; }
_Unwind_Word _Unwind_GetDataRelBase(_Unwind_Context ctx) { (void)ctx; return 0; }
void *_Unwind_FindEnclosingFunction(void *pc) { (void)pc; return 0; }
typedef void (*_Unwind_Trace_Fn)(void *unused, _Unwind_Context ctx);
_Unwind_Word _Unwind_Backtrace(_Unwind_Trace_Fn callback, void *unused) { (void)callback; (void)unused; return 0; }
const char *_Unwind_GetRegionName(_Unwind_Context ctx) { (void)ctx; return ""; }
const char *_Unwind_GetProcName(_Unwind_Context ctx) { (void)ctx; return ""; }
