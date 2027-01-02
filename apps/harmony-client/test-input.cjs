'use strict';
// Offline tests of the ArkTS logic. Run with node test-input.cjs <path-to-typescript>.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ts = require(process.argv[2] || 'typescript');
const read = name => fs.readFileSync(path.join(__dirname, name + '.ets'), 'utf8');

function compile(source, imports = {}) {
  const code = ts.transpileModule(source, { compilerOptions: {
    target: ts.ScriptTarget.ES2021, module: ts.ModuleKind.CommonJS
  }}).outputText;
  const exports = {};
  new Function('require', 'exports', code)(name => imports[name] || {}, exports);
  return exports;
}

test('repeat keeps destination and never increments the held-owner count', () => {
  const { KeyboardMappingSession, KeyPair } = compile(read('KeyMappings'));
  const session = new KeyboardMappingSession([new KeyPair(65, 66)]);
  const down = session.translate(65, true, 0x10);
  assert.deepEqual([down.key, down.send, down.modifiers], [66, true, 0]);
  assert.equal(session.translate(65, true, 0x10).send, true);
  assert.equal(session.translate(66, true, 0).send, false);
  assert.equal(session.translate(65, false, 0).send, false);
  assert.equal(session.translate(66, false, 0).send, true);
  assert.equal(session.translate(66, false, 0).send, false);
  assert.equal(session.translate(37, true, 0x10).modifiers, 0x10);
  assert.equal(session.translate(37, true, 0x10).send, true);
});

test('diagnostic markers retain the stored events without sending a network request', async () => {
  const { DiagnosticUpload } = compile(read('DiagnosticUpload'));
  const stored = {code: 'exit.crash', level: 'error', time: 5};
  DiagnosticUpload.loadEvents = () => [stored];
  DiagnosticUpload.utf8ByteLength = s => Buffer.byteLength(s);
  DiagnosticUpload.postToEndpoints = async body => JSON.parse(body);
  const result = await DiagnosticUpload.upload(['stream.last_diagnostics_present']);
  assert.ok(result.events.some(e => e.code === stored.code));
  assert.ok(result.events.length >= 3);
});

test('all built-in 3D layouts populate a separate keyboard and mouse profile', async () => {
  const preset = compile(read('parity-overlay/service/VirtualControlPresetStore'), {
    '../components/RightCameraLookZone': {
      defaultCameraLookZoneConfig: () => ({}), normalizeCameraLookZoneConfig: value => value
    },
    './streaming/MoonBridge': { BUTTON_LEFT: 1, BUTTON_MIDDLE: 2, BUTTON_RIGHT: 3 }
  });
  const gamepads = preset.BUILTIN_GAMEPAD_PRESETS.map(p => preset.parseGamepadPresetData(p.data));
  assert.deepEqual(gamepads.map(p => p.mirrorX), [false, false, true]);
  const page = read('parity-overlay/pages/StreamPage');
  const method = page.slice(page.indexOf('  private async applyKeysPreset('));
  const functions = method.slice(0, method.indexOf('\n  }') + 4);
  let savedKeys;
  const bindings = {
    parseKeysPresetData: preset.parseKeysPresetData,
    createDefaultKeyDef: () => ({}),
    CustomKeyStore: { switchProfile: async () => null, createProfile: async () => ({}),
      saveKeys: async keys => { savedKeys = keys; } },
    VirtualControlPresetStore: {list: async () => preset.BUILTIN_KEYS_PRESETS, setActiveId: async () => {}},
    PreferencesUtil: {put: async () => {}}, saveCameraLookZoneConfig: async () => {},
    CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY: 'visible', ToastQueue: {show: () => {}}, cameraLookModeLabel: () => ''
  };
  const moduleCode = 'import { ' + Object.keys(bindings).join(',') + ' } from "./bindings";' +
    'export class Page { ' + functions + ' }';
  const { Page } = compile(moduleCode, {'./bindings': bindings});
  assert.equal(preset.BUILTIN_KEYS_PRESETS.length, 6);
  for (const item of preset.BUILTIN_KEYS_PRESETS) {
    const page = new Page();
    page.setCustomKeysVisible = v => { page.visible = v; };
    const buttons = preset.parseKeysPresetData(item.data).buttons;
    await page.applyKeysPreset(item.id);
    assert.ok(page.visible);
    assert.equal(savedKeys.length, buttons.length);
    buttons.forEach((b, i) => {
      assert.equal(savedKeys[i].xPercent, b.xRatio);
      assert.equal(savedKeys[i].yPercent, b.yRatio);
      assert.equal(savedKeys[i].action.button ?? savedKeys[i].action.vk, b.mouseButton ?? b.vk);
    });
  }
});
