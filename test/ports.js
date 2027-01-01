// ポートの確かめ：127.0.0.1 で、もう使われている番号を見つける（通しの試験の、始める前の確かめに使う）
const net = require('net');

// 1 つの番号を、実際に待ち受けてみて確かめる（確かめたあとは、必ず閉じる）
const isBusy = (port) => new Promise((resolve, reject) => {
  const srv = net.createServer();
  srv.once('error', (e) => (e.code === 'EADDRINUSE' || e.code === 'EACCES' ? resolve(true) : reject(e)));   // 待ち受けに失敗したときは、開いていないので、閉じなくてよい
  srv.listen(port, '127.0.0.1', () => srv.close((e) => (e ? reject(e) : resolve(false))));
});

// 渡した番号のうち、使われているものを、渡した順で返す
async function busyPorts(ports) {
  const busy = [];
  for (const p of ports) if (await isBusy(p)) busy.push(p);
  return busy;
}

module.exports = { busyPorts };
