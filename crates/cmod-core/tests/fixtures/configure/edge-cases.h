/* Edge cases for the configure engine; expected output is CMake's. */

/* cmakedefine with and without a value */
#define ON_PLAIN
#define ON_VALUE some value abc
/* #undef OFF_PLAIN */
/* #undef OFF_VALUE */

/* indentation and whitespace after '#' */
  #define INDENTED_ON 1
/* #undef INDENTED_OFF */
	#define TAB_ON
#  define HASH_SPACE_ON value
#	define HASH_TAB_ON value
/* #undef HASH_SPACE_OFF */
/* #undef HASH_SPACE_INDENT_OFF */
#define	NAME_TAB_ON
#define  	 NAME_SPACES_ON x
int prefix_on; #define PREFIX_ON 1
/* #undef PREFIX_OFF */
#define FOO-BAR
#define ON_PLAIN repeated #define and # cmakedefine
#  define HASH_SPACE_ON #cmakedefine #  define
#cmakedefineX stays
#cmakedefine01X stays

/* cmakedefine01 */
#define D01_ON 1
#define D01_OFF 0
  #  define D01_INDENT_ON 1
#	define	D01_TAB_OFF 0
#define D01_TRAIL_ON // trailing abc 1
#define D01_TRAIL_OFF trailing 0
/* #undef MIX_B */
#define01 MIX_A #define MIX_C

/* dollar-brace and at-sign substitution */
#define MIXED "abc-abc-2"
#define ADJACENT abc2abc2
#define DOTTED dots dots slash
/* mail foo@example.com, a@ b@ c, @2, @ STR_ABC@, @unterminated */
/* $notavar $(MAKEVAR) $<GENEX:x> stray } brace, dollar at end $
/* backslash \abc and \n stay */
/* naïve abc */

/* truthiness */
/* #undef T_OFF */
#define T_OFF 0
/* #undef T_off */
#define T_off 0
/* #undef T_No */
#define T_No 0
/* #undef T_no */
#define T_no 0
/* #undef T_N */
#define T_N 0
/* #undef T_n */
#define T_n 0
#define T_Y "Y"
#define T_Y 1
/* #undef T_ZERO_STR */
#define T_ZERO_STR 0
#define T_ZERO_ZERO "00"
#define T_ZERO_ZERO 1
#define T_ZERO_POINT "0.0"
#define T_ZERO_POINT 1
/* #undef T_EMPTY */
#define T_EMPTY 0
/* #undef T_NOTFOUND */
#define T_NOTFOUND 0
#define T_notfound "notfound"
#define T_notfound 1
/* #undef T_FOO_NOTFOUND */
#define T_FOO_NOTFOUND 0
#define T_foo_notfound "foo-notfound"
#define T_foo_notfound 1
/* #undef T_IGNORE */
#define T_IGNORE 0
/* #undef T_FALSE */
#define T_FALSE 0
/* #undef T_False */
#define T_False 0
#define T_TRUE "TRUE"
#define T_TRUE 1
#define T_OFFX "OFFX"
#define T_OFFX 1
#define T_nope "nope"
#define T_nope 1
#define T_SPACE_OFF " OFF"
#define T_SPACE_OFF 1
#define T_abc "abc"
#define T_abc 1
/* #undef T_bool_false */
#define T_bool_false 0
#define T_bool_true "1"
#define T_bool_true 1
/* #undef T_int_0 */
#define T_int_0 0
#define T_int_2 "2"
#define T_int_2 1
#define T_int_neg "-1"
#define T_int_neg 1

/* the last line has no newline */ abc
