import bear from '$lib/assets/default-avatars/bear.svg';
import cat from '$lib/assets/default-avatars/cat.svg';
import cow from '$lib/assets/default-avatars/cow.svg';
import dog from '$lib/assets/default-avatars/dog.svg';
import fox from '$lib/assets/default-avatars/fox.svg';
import frog from '$lib/assets/default-avatars/frog.svg';
import ghost from '$lib/assets/default-avatars/ghost.svg';
import lion from '$lib/assets/default-avatars/lion.svg';
import monkey from '$lib/assets/default-avatars/monkey.svg';
import owl from '$lib/assets/default-avatars/owl.svg';
import panda from '$lib/assets/default-avatars/panda.svg';
import penguin from '$lib/assets/default-avatars/penguin.svg';
import pig from '$lib/assets/default-avatars/pig.svg';
import rabbit from '$lib/assets/default-avatars/rabbit.svg';
import turtle from '$lib/assets/default-avatars/turtle.svg';
import unicorn from '$lib/assets/default-avatars/unicorn.svg';

/** The bundled icons offered as ready-made avatars, as image URLs. */
export const DEFAULT_AVATAR_ICONS = [
	frog,
	cat,
	dog,
	fox,
	bear,
	panda,
	lion,
	pig,
	penguin,
	owl,
	turtle,
	unicorn,
	ghost,
	rabbit,
	cow,
	monkey,
];

const SIZE = 256;
const ICON_SIZE = 150;

/** The PNG data URL of the avatar for `icon`: the icon centred on a light grey disc. */
export async function defaultAvatar(icon: string): Promise<string> {
	const image = new Image();
	image.src = icon;
	await image.decode();

	const canvas = document.createElement('canvas');
	canvas.width = SIZE;
	canvas.height = SIZE;
	const ctx = canvas.getContext('2d')!;
	ctx.fillStyle = '#e5e7eb';
	ctx.beginPath();
	ctx.arc(SIZE / 2, SIZE / 2, SIZE / 2, 0, Math.PI * 2);
	ctx.fill();
	const offset = (SIZE - ICON_SIZE) / 2;
	ctx.drawImage(image, offset, offset, ICON_SIZE, ICON_SIZE);
	return canvas.toDataURL('image/png');
}
