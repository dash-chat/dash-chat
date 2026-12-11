import { tid } from '../selectors';
import { TestHelper } from './test-helper';

export class StayConnectedPage extends TestHelper {
	title = this.el(tid('stay-connected-title'));
	back = this.el(tid('stay-connected-back'));
	emailField = this.el(`${tid('stay-connected-email')} input`);
	termsLink = this.el(tid('stay-connected-terms-link'));
	continueButton = this.el(tid('stay-connected-continue-btn'));

	async ready() {
		await this.title.waitForExist();
	}

	async typeEmail(email: string) {
		await this.typeInto(`${tid('stay-connected-email')} input`, email);
	}
}
