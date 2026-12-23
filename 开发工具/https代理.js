/**
 * 局域网 HTTPS 反向代理。
 *
 * 为什么需要它：
 *   1. 浏览器只在安全上下文（HTTPS 或 localhost）里提供麦克风接口。手机通过局域网 IP + HTTP
 *      打开页面时 navigator.mediaDevices 是 undefined，网页录音直接不可用。
 *   2. 页面换成 HTTPS 之后，后端接口、媒体文件、MQTT 必须同源或走 wss，否则会被浏览器
 *      按「混合内容」拦掉。所以这个代理把前端、后端、MQTT 收在同一个 https 端口下。
 *
 * 用法：
 *   node https代理.js
 *   手机浏览器打开 https://192.168.1.105:5175/
 *   （首次会提示证书不受信任，选「高级 → 继续前往」，这是自签证书的正常表现）
 *   登录页填写：
 *     接口地址  https://192.168.1.105:5175/api/v1
 *     MQTT 地址 wss://192.168.1.105:5175/mqtt
 *
 * 证书在 证书/自签证书.pfx，密码 renwu-xitong，生成方式见同目录的 生成证书.ps1。
 */

const https = require('https');
const http = require('http');
const fs = require('fs');
const path = require('path');

const 监听端口 = 5175;
const 证书路径 = path.join(__dirname, '证书', '自签证书.pfx');
const 证书密码 = 'renwu-xitong';

// 按路径前缀决定转发给谁，顺序就是优先级：越靠前越先匹配。
// 最后一个是兜底，交给 H5 开发服务器。
const 路由表 = [
	{ 名称: '后端', 前缀: ['/api/', '/media/', '/health', '/_AMapService/'], 主机: '192.168.1.105', 端口: 8080 },
	{ 名称: 'MQTT', 前缀: ['/mqtt'], 主机: '192.168.1.106', 端口: 8083 },
	{ 名称: '前端开发服务器', 前缀: ['/'], 主机: '127.0.0.1', 端口: 5174 },
];

function 选路(地址) {
	for (const 项 of 路由表) {
		for (const 前缀 of 项.前缀) {
			if (地址 === 前缀 || 地址.startsWith(前缀)) {
				return 项;
			}
		}
	}
	return 路由表[路由表.length - 1];
}

/** 把上游响应头拼成 HTTP 报文头，WebSocket 升级和异常响应都要用它 */
function 拼响应头(状态码, 状态文本, 头) {
	let 报文 = 'HTTP/1.1 ' + 状态码 + ' ' + (状态文本 || '') + '\r\n';
	for (const [键, 值] of Object.entries(头)) {
		if (Array.isArray(值)) {
			for (const 项 of 值) {
				报文 += 键 + ': ' + 项 + '\r\n';
			}
		} else {
			报文 += 键 + ': ' + 值 + '\r\n';
		}
	}
	return 报文 + '\r\n';
}

const 服务 = https.createServer(
	{ pfx: fs.readFileSync(证书路径), passphrase: 证书密码 },
	(请求, 响应) => {
		const 目标 = 选路(请求.url);

		const 代理请求 = http.request(
			{
				host: 目标.主机,
				port: 目标.端口,
				method: 请求.method,
				path: 请求.url,
				// 原样带上请求头：Range（音频拖动）、Authorization、Host 都靠它
				headers: 请求.headers,
			},
			(代理响应) => {
				响应.writeHead(代理响应.statusCode, 代理响应.headers);
				代理响应.pipe(响应);
			}
		);

		代理请求.on('error', (错误) => {
			console.error('[' + 目标.名称 + '] 转发失败 ' + 请求.method + ' ' + 请求.url + '：' + 错误.message);
			if (!响应.headersSent) {
				响应.writeHead(502, { 'Content-Type': 'text/plain; charset=utf-8' });
			}
			响应.end('代理转发失败：' + 错误.message);
		});

		请求.pipe(代理请求);
	}
);

// WebSocket 升级：MQTT 走 /mqtt，H5 开发服务器的热更新走其余路径。
// 这里必须自己搬运套接字，因为升级之后就是全双工管道，普通的请求/响应模型接不住。
服务.on('upgrade', (请求, 客户端套接字, 头部数据) => {
	const 目标 = 选路(请求.url);

	const 代理请求 = http.request({
		host: 目标.主机,
		port: 目标.端口,
		method: 请求.method,
		path: 请求.url,
		headers: 请求.headers,
	});

	代理请求.on('upgrade', (代理响应, 代理套接字, 代理头部) => {
		客户端套接字.write(拼响应头(代理响应.statusCode, 代理响应.statusMessage, 代理响应.headers));
		if (代理头部 && 代理头部.length > 0) {
			客户端套接字.write(代理头部);
		}
		if (头部数据 && 头部数据.length > 0) {
			代理套接字.write(头部数据);
		}
		代理套接字.pipe(客户端套接字);
		客户端套接字.pipe(代理套接字);
		代理套接字.on('error', () => 客户端套接字.destroy());
		客户端套接字.on('error', () => 代理套接字.destroy());
	});

	// 上游没有升级成 WebSocket（比如返回了 404），按普通响应原样回给客户端
	代理请求.on('response', (代理响应) => {
		客户端套接字.write(拼响应头(代理响应.statusCode, 代理响应.statusMessage, 代理响应.headers));
		代理响应.pipe(客户端套接字);
	});

	代理请求.on('error', (错误) => {
		console.error('[' + 目标.名称 + '] WebSocket 升级失败 ' + 请求.url + '：' + 错误.message);
		客户端套接字.destroy();
	});

	代理请求.end();
});

服务.on('clientError', (错误, 套接字) => {
	套接字.destroy();
});

服务.listen(监听端口, '0.0.0.0', () => {
	console.log('HTTPS 代理已启动：https://192.168.1.105:' + 监听端口 + '/');
	console.log('  接口地址：https://192.168.1.105:' + 监听端口 + '/api/v1');
	console.log('  MQTT 地址：wss://192.168.1.105:' + 监听端口 + '/mqtt');
	console.log('  按 Ctrl+C 停止');
});
