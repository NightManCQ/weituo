/**
 * 聊天消息页图标映射。
 *
 * 设计稿用的是 Material Symbols 字体图标（<span>arrow_back</span> + 颜色 class），
 * App 端没有这个字体，所以改成按「图标名 + 颜色」取对应的 SVG 图片。
 * static/liaotian_xin_icons 下的文件名规则：图标名_颜色十六进制小写.svg
 */

// 设计稿里的颜色 class 与十六进制色的对应关系
const 颜色表: Record<string, string> = {
	yan_se_zhu_wen: '191C1B',
	yan_se_ci_wen: '40493E',
	yan_se_zhu_se: '1F6C2C',
	yan_se_zhu_rong_qi: '59A55D',
	yan_se_bai: 'FFFFFF',
	yan_se_shen_lv: '00360D',
	yan_se_cheng: 'ECA23F',
	yan_se_shen_cheng: '8A5300',
	yan_se_jin_shen: '3B2100',
	yan_se_jin_wan_cheng: '6B5124',
	yan_se_zhong_guo_hong: 'B82118',
	yan_se_hong_wan_cheng: '6E3430',
	yan_se_wei_xian: 'BA1A1A',
	yan_se_ti_shi_tu_biao: '8AD98B',
	yan_se_jin_yong: '8A9488'
};

// 图标资源版本号：改动 static 下任意图标文件后把这里加一。
// 静态资源 URL 不带哈希，浏览器按启发式缓存长期复用同一地址，图标改了也看不出来；
// 加版本参数可强制重新拉取。
const 图标资源版本 = '20261219a'

/**
 * 取图标路径。
 * @param 名称 图标名，与设计稿 Material Symbols 名称一致
 * @param 颜色类 设计稿里的颜色 class，如 yan_se_zhu_se
 */
export function 图标路径(名称: string, 颜色类: string): string {
	const 十六进制 = 颜色表[颜色类]
	if (十六进制 == null) {
		console.error('缺少聊天图标颜色', 名称, 颜色类)
		return ''
	}
	const 路径 = '/static/liaotian_xin_icons/' + 名称 + '_' + 十六进制.toLowerCase() + '.svg'
	// #ifdef WEB
	return 路径 + '?v=' + 图标资源版本
	// #endif
	// #ifndef WEB
	return 路径
	// #endif
}
