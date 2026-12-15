import test from 'node:test';
import assert from 'node:assert/strict';
import { moon, remaining } from './moon.js';

test('Moon rocks gently', () => assert.ok(moon.period >= 1));
test('Starts at 15 min', () => assert.equal(remaining(0, 0, 15), 15));
test('One minute left', () => assert.equal(remaining(0, 14, 15), 1));
test('Stops at zero', () => assert.equal(remaining(0, 16, 15), 0));
