const assert = require('node:assert/strict');
const {stripTypeScriptTypes} = require('node:module');
const {readFileSync} = require('node:fs');
const {test} = require('node:test');
const source = readFileSync(__dirname + '/InviteService.ets', 'utf8')
  .replace(/^import .*$/gm, '').replace(/^export /gm, '');
const code = stripTypeScriptTypes(source);
const tcpPortMap = {48989:48989, 48984:48984, 48011:48011, 49010:49010};
const udpPortMap = {48998:48998,48999:48999,49000:49000,49010:49010};
const valid = {listenHost:'127.42.19.18',tcpPortMap,udpPortMap};
function setup(stats) {
  const stopped = [];
  const bridge = {
    tunnelStatsJson: () => JSON.stringify(stats),
    tunnelStartInviteWithIdentity: async () => 3,
    tunnelStartInvite: async () => 4,
    tunnelStartJson: async () => 5,
    tunnelFileTransferPort: () => 52050,
    tunnelStop: h => stopped.push(h),
    tunnelPeerAddress: () => {throw Error('must not use remote ICE peer');}
  };
  const svc = new Function('MoonBridge','Logger',code+'\nreturn InviteService;')(bridge,{warn(){}});
  return {svc,stopped};
}
test('all starts select the bound loopback and actual file port', async () => {
  const {svc,stopped} = setup(valid);
  const sessions = [await svc.startP2pTunnelWithIdentity('invite','cert','key'),
    await svc.startP2pTunnel('invite'),await svc.startP2pTunnelJson('{}')];
  assert.deepEqual(sessions, [3,4,5].map(handle => ({
    handle,localAddress:valid.listenHost,fileTransferPort:52050
  })));
  assert.deepEqual(stopped, []);
});
test('stop incomplete, expired, foreign and incompatible bindings', async () => {
  for(const stats of [{}, {...valid,listenHost:'192.168.1.2'},
    {...valid,listenHost:'127.1.1.999'}, {...valid,tcpPortMap:{}},
    {...valid,tcpPortMap:{...tcpPortMap,48011:51234}},
    {...valid,udpPortMap:{...udpPortMap,49000:51111}}]) {
    const {svc,stopped} = setup(stats);
    assert.equal(await svc.startP2pTunnel('invite'),null);
    assert.deepEqual(stopped,[4]);
  }
});
