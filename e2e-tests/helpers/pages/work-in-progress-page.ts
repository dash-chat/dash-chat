import { tid } from '../selectors';
import { TestHelper } from './test-helper';

export class WorkInProgressPage extends TestHelper {
	title = this.el(tid('work-in-progress-title'));
	back = this.el(tid('work-in-progress-back'));
	continueButton = this.el(tid('work-in-progress-continue-btn'));

	async ready() {
		await this.title.waitForExist();
	}
}
