export class Account {
  id: string;
  name: string;
  plan: string;
  ownerName: string;
  ownerEmail: string;
  welcomedAt: Date | null;

  constructor(row: { id: string; name: string; plan: string; owner_name: string; owner_email: string; welcomed_at: Date | null }) {
    this.id = row.id;
    this.name = row.name;
    this.plan = row.plan;
    this.ownerName = row.owner_name;
    this.ownerEmail = row.owner_email;
    this.welcomedAt = row.welcomed_at;
  }

  async save(): Promise<void> {}
}
