import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { z } from "zod";

const schema = z.object({
  email: z.string().email(),
  password: z.string().min(12),
});

export type Signup = z.infer<typeof schema>;

/** The sign-up form: validated with zod before it is sent. */
export function SignupForm({ onSubmit }: { onSubmit: (values: Signup) => void }) {
  const { register, handleSubmit, formState } = useForm<Signup>({ resolver: zodResolver(schema) });
  return (
    <form onSubmit={handleSubmit(onSubmit)}>
      <input type="email" {...register("email")} />
      <input type="password" {...register("password")} />
      {formState.errors.password ? <p role="alert">At least 12 characters.</p> : null}
      <button type="submit">Sign up</button>
    </form>
  );
}
