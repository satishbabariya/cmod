#include <cstdio>
enum Op {
#define OP(name, n) name = n,
#include "calc/ops.inc"
#undef OP
};
int main() {
#define OP(name, n) std::printf("%s=%d\n", #name, n);
#include "calc/ops.inc"
#undef OP
  return mul == 2 ? 0 : 1;
}
