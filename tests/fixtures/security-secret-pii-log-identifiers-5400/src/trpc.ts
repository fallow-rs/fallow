declare const schema: unknown;
declare const t: {
  procedure: {
    input(inputSchema: unknown): {
      mutation(handler: (opts: { input: Input; ctx: Context }) => unknown): unknown;
    };
  };
};

interface Input {
  id: string;
  ownerUserId: string;
  templateIds: string[];
  user_id: string;
  email: string;
  sessionId: string;
  nationalId: string;
  session: { id: string; status: string };
  profile: { name: string };
  payload: { folderId: string };
  teamId: string;
  range: string;
  from: string;
  to: string;
  envelopeIds: string[];
  envelopeType: string;
  folderId: string;
  version: number;
  perPage: number;
  isPublic: boolean;
  sendEmail: boolean;
  type: string;
  event: unknown;
  sendTo: string;
}

declare function findUser(id: string): { email: string };

interface Context {
  logger: { info(value: unknown): void };
}

// Identifier fields only: none of these log calls fire.
export const deleteAttachment = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { id } = input;
  ctx.logger.info({ input: { id } });
});

export const deleteTransport = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ input: { id: input.id } });
});

export const createEnvelope = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ input: { folderId: input.payload.folderId } });
});

export const getTemplates = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { templateIds, ownerUserId, user_id } = input;
  ctx.logger.info({ input: { templateIds, ownerUserId, user_id } });
  console.log(`deleting ${input.id}`);
});

// Other fields or the whole input: each log call fires.
export const updateEmail = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { id, email } = input;
  ctx.logger.info({ input: { id, email } });
});

export const logWholeInput = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ id: input.id, input });
});

export const logSession = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ sessionId: input.sessionId });
});

export const logEmailField = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ id: input.email });
});

export const logOptionalField = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { id } = input;
  ctx.logger.info({ id, email: input?.email });
});

export const logRecord = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const user = findUser(input.id);
  ctx.logger.info({ id: input.id, user });
});

export const logSessionField = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ id: input.session.id });
});

export const logNestedField = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ id: input.id, name: input.profile.name });
});

export const logNationalId = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ nationalId: input.nationalId });
});

// Known limit: the check reads names, not where a value comes from. A local
// named `id` that holds the email still counts as an identifier.
export const logRenamedField = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { email: id } = input;
  ctx.logger.info({ id });
});

// Metadata fields with identifiers (issue #6310): none of these log calls fire.
export const getStats = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { teamId, range, from, to } = input;
  ctx.logger.info({ input: { teamId, range, from, to } });
});

export const moveEnvelopes = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { envelopeIds, envelopeType, folderId, version, perPage } = input;
  ctx.logger.info({ input: { envelopeIds, envelopeType, folderId, version, perPage } });
});

export const sendDocument = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ id: input.id, isPublic: input.isPublic, sendEmail: input.sendEmail });
});

// A metadata field next to another field, a whole event object or an
// address flag: each log call fires.
export const logTypeAndEmail = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { type, email } = input;
  ctx.logger.info({ type, email });
});

export const logEvent = t.procedure.input(schema).mutation(({ input, ctx }) => {
  const { event } = input;
  ctx.logger.info({ event });
});

export const logSendTo = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ sendTo: input.sendTo });
});

export const logSessionStatus = t.procedure.input(schema).mutation(({ input, ctx }) => {
  ctx.logger.info({ status: input.session.status });
});
