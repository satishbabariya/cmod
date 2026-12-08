// The only source of calc-lib: it includes the table mkinc writes, and no
// system header, so it compiles for any target without a sysroot.
enum Op {
#define OP(name, n) name = n,
#include "calc/ops.inc"
#undef OP
};

int calc_op_count() { return mul + 1; }
