interface Read<Id, Value> {
	ids: Map<string, Id>;
	values: Promise<Map<string, Value>>;
}

/** A reader of one value that sends the reads made in the same tick, for the
 * same `group`, as one call of `readMany`. `null` for an id it returns no
 * value for. */
export function readPerTick<Id, Value>(
	readMany: (group: string, ids: Id[]) => Promise<Value[]>,
	keyOf: (id: Id) => string,
	idOf: (value: Value) => Id,
): (group: string, id: Id) => Promise<Value | null> {
	const reads = new Map<string, Read<Id, Value>>();

	const readInThisTick = (group: string): Read<Id, Value> => {
		const reading = reads.get(group);
		if (reading !== undefined) return reading;

		const ids = new Map<string, Id>();
		const values = new Promise<void>(resolve => setTimeout(resolve))
			.then(() => {
				reads.delete(group);
				return readMany(group, [...ids.values()]);
			})
			.then(
				values => new Map(values.map(value => [keyOf(idOf(value)), value])),
			);
		const read = { ids, values };
		reads.set(group, read);
		return read;
	};

	return async (group, id) => {
		const read = readInThisTick(group);
		read.ids.set(keyOf(id), id);
		return (await read.values).get(keyOf(id)) ?? null;
	};
}
