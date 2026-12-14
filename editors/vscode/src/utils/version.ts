/**
 * Semantic versions of cmod as `cmod --version` prints them
 * (`cmod 0.1.0-alpha.21`), compared by SemVer precedence. No `vscode`
 * import, so it is tested without an editor (test/unit/version.test.ts).
 */

/** The first `MAJOR.MINOR.PATCH[-PRERELEASE]` in `text`, or `undefined`. */
export function parseVersion(text: string): string | undefined {
    return /\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?/.exec(text)?.[0];
}

/**
 * Negative when `a` precedes `b`, zero when equal, positive when it
 * follows: numbers numerically, a pre-release before its release, and
 * pre-release identifiers one by one (`alpha.9` < `alpha.10`).
 */
export function compareVersions(a: string, b: string): number {
    const split = (v: string) => {
        const [core, pre] = v.split('-', 2);
        return { core: core.split('.').map(Number), pre: pre === undefined ? [] : v.slice(core.length + 1).split('.') };
    };
    const x = split(a);
    const y = split(b);
    for (let i = 0; i < 3; i++) {
        if (x.core[i] !== y.core[i]) {
            return x.core[i] - y.core[i];
        }
    }
    if (x.pre.length === 0 || y.pre.length === 0) {
        return y.pre.length - x.pre.length;
    }
    for (let i = 0; i < Math.min(x.pre.length, y.pre.length); i++) {
        const p = x.pre[i];
        const q = y.pre[i];
        if (p === q) {
            continue;
        }
        const pn = /^\d+$/.test(p);
        const qn = /^\d+$/.test(q);
        if (pn && qn) {
            return Number(p) - Number(q);
        }
        if (pn !== qn) {
            return pn ? -1 : 1;
        }
        return p < q ? -1 : 1;
    }
    return x.pre.length - y.pre.length;
}

/**
 * Whether the `cmod --version` output `reported` is `wanted` or newer: the
 * extension takes a newer cmod it finds, and downloads `wanted` only when
 * none is at least that (#262).
 */
export function isAtLeast(reported: string | undefined, wanted: string): boolean {
    const version = reported === undefined ? undefined : parseVersion(reported);
    return version !== undefined && compareVersions(version, wanted) >= 0;
}
