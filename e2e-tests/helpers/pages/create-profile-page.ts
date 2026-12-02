import { tid } from '../selectors';
import { StayConnectedPage } from './stay-connected-page';
import { TestHelper } from './test-helper';
import { WelcomePage } from './welcome-page';
import { WorkInProgressPage } from './work-in-progress-page';

export class CreateProfilePage extends TestHelper {
	nameInput = this.el(tid('create-profile-name'));
	surnameInput = this.el(tid('create-profile-surname'));
	createButton = this.el(tid('create-profile-create-btn'));
	back = this.el(tid('create-profile-back'));

	async ready() {
		await this.nameInput.waitForExist();
	}

	nameInputIsFocused(): Promise<boolean> {
		return this.agent.execute(
			(sel: string) => document.activeElement === document.querySelector(sel),
			`${tid('create-profile-name')} input`,
		);
	}

	async typeName(name: string, surname?: string) {
		await this.typeInto(`${tid('create-profile-name')} input`, name);
		if (surname !== undefined) {
			await this.typeInto(`${tid('create-profile-surname')} input`, surname);
		}
	}

	/** Walk the whole first-launch flow: welcome screen → work in progress →
	 *  stay connected (leaving no email) → profile → chat list.
	 *  Without a `surname` the optional field is left untouched. */
	async createProfile(name: string, surname?: string) {
		await new WelcomePage(this.agent).tapContinue();
		const workInProgressPage = new WorkInProgressPage(this.agent);
		// The compat suite drives older builds, whose welcome screen leads
		// straight to the profile.
		await this.agent.waitUntil(
			async () =>
				(await workInProgressPage.title.isExisting()) ||
				(await this.nameInput.isExisting()),
		);
		if (await workInProgressPage.title.isExisting()) {
			await workInProgressPage.continueButton.click();
			const stayConnectedPage = new StayConnectedPage(this.agent);
			await stayConnectedPage.ready();
			await stayConnectedPage.continueButton.click();
		}
		await this.ready();
		await this.typeName(name, surname);
		// The button rides above the keyboard, so a tap aimed while a slow keyboard
		// is still opening lands on the spot the button just left.
		await this.closeKeyboard();
		await this.createButton.click();
		await this.agent.$(tid('all-chats-empty')).waitForExist();
	}
}
