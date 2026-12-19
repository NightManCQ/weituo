const 图标资源: Record<string, string> = {
	add: '/static/liaotian/icons/add.svg',
	add_white: '/static/liaotian/icons/add_white.svg',
	add_photo_alternate: '/static/liaotian/icons/image_primary.svg',
	arrow_back: '/static/lv_icons/wei_tuo/arrow_back.svg',
	arrow_back_white: '/static/liaotian/icons/arrow_back_white.svg',
	assignment_turned_in: '/static/liaotian/icons/task_alt.svg',
	call: '/static/liaotian/icons/call.svg',
	call_accent: '/static/liaotian/icons/call_accent.svg',
	call_dark: '/static/liaotian/icons/call_dark.svg',
	call_end: '/static/liaotian/icons/call_end.svg',
	cameraswitch: '/static/liaotian/icons/videocam_white.svg',
	campaign: '/static/woderenwu/icons/campaign_primary.svg',
	check_circle_accent: '/static/liaotian/icons/check_circle_accent.svg',
	check_circle_gold: '/static/liaotian/icons/check_circle_gold.svg',
	check_circle: '/static/liaotian/icons/task_alt.svg',
	chevron_left: '/static/lv_icons/wei_tuo/arrow_back.svg',
	chevron_right: '/static/lv_icons/wei_tuo/chevron_right.svg',
	close: '/static/lv_icons/hao_you/close.svg',
	content_copy: '/static/liaotian/icons/content_copy.svg',
	download: '/static/liaotian/icons/download.svg',
	drafts: '/static/liaotian/icons/drafts.svg',
	edit_note: '/static/liaotian/icons/edit_note.svg',
	expand_less: '/static/liaotian/icons/expand_less.svg',
	folder_zip: '/static/liaotian/icons/folder_zip.svg',
	format_quote: '/static/liaotian/icons/format_quote.svg',
	format_quote_accent: '/static/liaotian/icons/format_quote_accent.svg',
	format_quote_dark: '/static/liaotian/icons/format_quote_dark.svg',
	graphic_eq: '/static/liaotian/icons/graphic_eq.svg',
	groups: '/static/lianxiren/icons/diversity_3.svg',
	hourglass_top: '/static/liaotian/icons/hourglass_top.svg',
	how_to_vote: '/static/fabuweituo/icons_qian/where_to_vote.svg',
	image: '/static/liaotian/icons/image_primary.svg',
	inventory_2: '/static/liaotian/icons/inventory_2.svg',
	keyboard: '/static/liaotian/icons/keyboard.svg',
	lock: '/static/liaotian/icons/lock.svg',
	lock_dark: '/static/lv_icons/yong_hu/lock.svg',
	mic: '/static/liaotian/icons/mic.svg',
	mic_off: '/static/liaotian/icons/mic_white.svg',
	mic_white: '/static/liaotian/icons/mic_white.svg',
	more_vert: '/static/lv_icons/hao_you/more_vert.svg',
	pause: '/static/liaotian/icons/pause.svg',
	pause_dark: '/static/liaotian/icons/pause_dark.svg',
	paid: '/static/liaotian/icons/paid.svg',
	person: '/static/liaotian/icons/person.svg',
	person_accent: '/static/liaotian/icons/person_accent.svg',
	phone_missed: '/static/liaotian/icons/phone_missed.svg',
	phone_missed_red: '/static/liaotian/icons/phone_missed_red.svg',
	play_arrow: '/static/liaotian/icons/play_arrow.svg',
	play_arrow_dark: '/static/liaotian/icons/play_arrow_dark.svg',
	progress_activity: '/static/liaotian/icons/sync.svg',
	progress_activity_dark: '/static/liaotian/icons/sync_dark.svg',
	radio_button_checked: '/static/liaotian/icons/check.svg',
	radio_button_unchecked: '/static/liaotian/icons/radio_button_unchecked.svg',
	receipt_long: '/static/liaotian/icons/receipt_long.svg',
	redeem: '/static/liaotian/icons/redeem.svg',
	redeem_china_red: '/static/liaotian/icons/redeem_china_red.svg',
	redeem_white: '/static/liaotian/icons/redeem_white.svg',
	search: '/static/lv_icons/shijie/search.svg',
	send: '/static/liaotian/icons/send.svg',
	sentiment_satisfied: '/static/liaotian/icons/sentiment_satisfied.svg',
	sentiment_satisfied_primary: '/static/liaotian/icons/sentiment_satisfied_primary.svg',
	sync: '/static/liaotian/icons/sync_orange.svg',
	task_alt: '/static/liaotian/icons/task_alt.svg',
	toll: '/static/liaotian/icons/toll.svg',
	toll_jin_shen: '/static/liaotian/icons/toll_jin_shen.svg',
	toll_jin_wan_cheng: '/static/liaotian/icons/toll_jin_wan_cheng.svg',
	upload_file: '/static/liaotian/icons/attach_file.svg',
	verified: '/static/liaotian/icons/verified.svg',
	verified_user: '/static/liaotian/icons/verified_user.svg',
	videocam: '/static/liaotian/icons/videocam.svg',
	videocam_off: '/static/liaotian/icons/videocam_off.svg',
	videocam_off_red: '/static/liaotian/icons/videocam_off_red.svg',
	videocam_dark: '/static/liaotian/icons/videocam_dark.svg',
	visibility: '/static/liaotian/icons/visibility.svg',
	volume_up: '/static/liaotian/icons/volume_up.svg',
}

// 图标资源版本号：改动 static 下任意图标文件后把这里加一。
// 静态资源 URL 不带哈希，浏览器按启发式缓存长期复用同一地址，图标颜色改了也看不出来；
// 加版本参数可强制重新拉取。
const 图标资源版本 = '20261218a'

export function 图标路径(名称: string): string {
	const 路径 = 图标资源[名称]
	if (路径 == null) {
		console.error('缺少聊天图标资源', 名称)
		return ''
	}
	// #ifdef WEB
	return 路径 + '?v=' + 图标资源版本
	// #endif
	// #ifndef WEB
	return 路径
	// #endif
}
