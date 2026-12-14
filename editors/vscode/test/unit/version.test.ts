// Plain Node tests (`node --test`), without an editor: see package.json's
// "test:unit".
import { test } from 'node:test';
import * as assert from 'node:assert/strict';
import { compareVersions, isAtLeast, parseVersion } from '../../src/utils/version';

test('parses the version cmod --version prints', () => {
    assert.equal(parseVersion('cmod 0.1.0-alpha.21'), '0.1.0-alpha.21');
    assert.equal(parseVersion('cmod 1.2.3\n'), '1.2.3');
    assert.equal(parseVersion('cmod'), undefined);
});

test('orders versions by SemVer precedence', () => {
    const ordered = ['0.1.0-alpha.3', '0.1.0-alpha.9', '0.1.0-alpha.10', '0.1.0-alpha.21', '0.1.0-beta.1', '0.1.0', '0.1.1', '0.2.0', '1.0.0'];
    for (let i = 0; i + 1 < ordered.length; i++) {
        assert.ok(compareVersions(ordered[i], ordered[i + 1]) < 0, `${ordered[i]} < ${ordered[i + 1]}`);
        assert.ok(compareVersions(ordered[i + 1], ordered[i]) > 0, `${ordered[i + 1]} > ${ordered[i]}`);
    }
    assert.equal(compareVersions('0.1.0-alpha.21', '0.1.0-alpha.21'), 0);
});

test('accepts the wanted version or a newer one', () => {
    assert.ok(isAtLeast('cmod 0.1.0-alpha.21', '0.1.0-alpha.21'));
    assert.ok(isAtLeast('cmod 0.1.0-alpha.22', '0.1.0-alpha.21'));
    assert.ok(isAtLeast('cmod 0.1.0', '0.1.0-alpha.21'));
    assert.ok(!isAtLeast('cmod 0.1.0-alpha.3', '0.1.0-alpha.21'));
    assert.ok(!isAtLeast(undefined, '0.1.0-alpha.21'));
    assert.ok(!isAtLeast('not cmod', '0.1.0-alpha.21'));
});
